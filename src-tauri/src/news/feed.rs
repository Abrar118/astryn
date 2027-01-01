//! Pure RSS 2.0, RSS 1.0/RDF, and Atom feed parser. Never panics.

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use reqwest::Url;
use scraper::{Html, Node, Selector};
use time::format_description::well_known::{Rfc2822, Rfc3339};
use time::{Date, Duration, Month, OffsetDateTime, PrimitiveDateTime, Time, UtcOffset};

use super::outlets::Outlet;

const MAX_SUMMARY_CHARS: usize = 1_000;
const MAX_TITLE_CHARS: usize = 300;
/// A feed is untrusted: these keep one of them from filling memory or stalling a refresh.
const MAX_ITEMS: usize = 200;
const MAX_FIELD_BYTES: usize = 64 * 1024;
const MAX_ENTITY_BYTES: usize = 16;
const MAX_AGE: Duration = Duration::days(7);
const MAX_FUTURE: Duration = Duration::hours(2);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub title: String,
    pub summary: String,
    pub url: String,
    pub image_url: Option<String>,
    pub published: OffsetDateTime,
}

#[derive(Clone, Copy)]
enum Field {
    Title,
    Link,
    Description,
    Summary,
    Content,
    PubDate,
    Published,
    Updated,
    DcDate,
}

#[derive(Default)]
struct RawItem {
    title: Option<String>,
    link_alt: Option<String>,
    link_no_rel: Option<String>,
    link_text: Option<String>,
    description: Option<String>,
    summary: Option<String>,
    content: Option<String>,
    pub_date: Option<String>,
    published: Option<String>,
    updated: Option<String>,
    dc_date: Option<String>,
    media_image: Option<(u32, String)>,
    enclosure_image: Option<String>,
}

impl RawItem {
    fn slot_mut(&mut self, field: Field) -> &mut Option<String> {
        match field {
            Field::Title => &mut self.title,
            Field::Link => &mut self.link_text,
            Field::Description => &mut self.description,
            Field::Summary => &mut self.summary,
            Field::Content => &mut self.content,
            Field::PubDate => &mut self.pub_date,
            Field::Published => &mut self.published,
            Field::Updated => &mut self.updated,
            Field::DcDate => &mut self.dc_date,
        }
    }

    fn append(&mut self, field: Field, text: &str) {
        if let Some(buf) = self.slot_mut(field).as_mut() {
            let mut end = text.len().min(MAX_FIELD_BYTES.saturating_sub(buf.len()));
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            buf.push_str(&text[..end]);
        }
    }
}

pub fn parse(xml: &[u8], outlet: &Outlet, now: OffsetDateTime) -> Vec<Item> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().check_end_names = false;
    let mut buf = Vec::new();

    let mut items = Vec::new();
    let mut in_item = false;
    let mut item_tag = String::new();
    let mut current = RawItem::default();
    let mut path: Vec<String> = Vec::new();
    let mut active: Option<Field> = None;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Eof) | Err(_) => break,
            Ok(Event::Start(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_ascii_lowercase();
                if !in_item {
                    if is_item_tag(&name) {
                        in_item = true;
                        item_tag = name;
                        current = RawItem::default();
                        path.clear();
                        active = None;
                    }
                } else {
                    handle_attrs(&name, &e, &path, &mut current);
                    active = if path.is_empty() {
                        let has_href = local_name(&name) == "link"
                            && !is_media(&name)
                            && attr_value(&e, b"href").is_some();
                        if has_href {
                            None
                        } else if let Some(field) = field_for(&name) {
                            let slot = current.slot_mut(field);
                            if slot.as_deref().is_none_or(|s| s.trim().is_empty()) {
                                *slot = Some(String::new());
                                Some(field)
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    } else {
                        // Unescaped markup inside a field (`<title><a>…</a></title>`)
                        // still belongs to that field.
                        active
                    };
                    path.push(name);
                }
            }
            Ok(Event::Empty(e)) => {
                if in_item {
                    let name = String::from_utf8_lossy(e.name().as_ref()).to_ascii_lowercase();
                    handle_attrs(&name, &e, &path, &mut current);
                }
            }
            Ok(Event::Text(e)) => {
                if let Some(field) = active {
                    let text = String::from_utf8_lossy(e.as_ref());
                    current.append(field, &text);
                }
            }
            Ok(Event::CData(e)) => {
                if let Some(field) = active {
                    let text = String::from_utf8_lossy(e.as_ref());
                    current.append(field, &text);
                }
            }
            Ok(Event::GeneralRef(e)) => {
                if let Some(field) = active {
                    let name: &[u8] = &e;
                    let entity = format!("&{};", String::from_utf8_lossy(name));
                    current.append(field, &entity);
                }
            }
            Ok(Event::End(e)) => {
                if in_item {
                    let end_name = String::from_utf8_lossy(e.name().as_ref()).to_ascii_lowercase();
                    if let Some(pos) = path.iter().rposition(|p| p == &end_name) {
                        path.truncate(pos);
                        if path.is_empty() {
                            active = None;
                        }
                    } else if path.is_empty() || end_name == item_tag {
                        if let Some(item) = finalize(current, outlet, now) {
                            items.push(item);
                            if items.len() >= MAX_ITEMS {
                                break;
                            }
                        }
                        in_item = false;
                        current = RawItem::default();
                        path.clear();
                        active = None;
                    }
                }
            }
            _ => {}
        }
        buf.clear();
    }

    items
}

fn local_name(name: &str) -> &str {
    match name.find(':') {
        Some(i) => &name[i + 1..],
        None => name,
    }
}

fn is_media(name: &str) -> bool {
    name.starts_with("media:")
}

fn is_item_tag(name: &str) -> bool {
    !is_media(name) && matches!(local_name(name), "item" | "entry")
}

fn in_media_group(path: &[String]) -> bool {
    path.iter().all(|p| is_media(p) && local_name(p) == "group")
}

fn field_for(name: &str) -> Option<Field> {
    // Keep media:* distinct so media:title / media:description never replace item text.
    if is_media(name) {
        return None;
    }
    match local_name(name) {
        "title" => Some(Field::Title),
        "link" => Some(Field::Link),
        "description" => Some(Field::Description),
        "summary" => Some(Field::Summary),
        "content" => Some(Field::Content),
        "encoded" if name == "content:encoded" => Some(Field::Content),
        "pubdate" => Some(Field::PubDate),
        "published" => Some(Field::Published),
        "updated" => Some(Field::Updated),
        "date" if name == "dc:date" => Some(Field::DcDate),
        _ => None,
    }
}

fn attr_value(e: &BytesStart<'_>, target: &[u8]) -> Option<String> {
    for attr in e.attributes().flatten() {
        if attr.key.as_ref().eq_ignore_ascii_case(target) {
            return Some(String::from_utf8_lossy(attr.value.as_ref()).into_owned());
        }
    }
    None
}

fn handle_attrs(name: &str, e: &BytesStart<'_>, path: &[String], raw: &mut RawItem) {
    let local = local_name(name);
    if path.is_empty() && !is_media(name) && local == "link" {
        if let Some(href) = attr_value(e, b"href") {
            let rel = attr_value(e, b"rel")
                .map(|r| r.trim().to_ascii_lowercase())
                .unwrap_or_default();
            if rel == "alternate" {
                if raw.link_alt.is_none() {
                    raw.link_alt = normalize_link_url(&href);
                }
            } else if rel.is_empty() && raw.link_no_rel.is_none() {
                raw.link_no_rel = normalize_link_url(&href);
            }
        }
        return;
    }

    if is_media(name) && matches!(local, "content" | "thumbnail") && in_media_group(path) {
        let medium = attr_value(e, b"medium")
            .map(|m| m.trim().to_ascii_lowercase())
            .unwrap_or_default();
        let ty = attr_value(e, b"type")
            .map(|t| t.trim().to_ascii_lowercase())
            .unwrap_or_default();
        if matches!(medium.as_str(), "video" | "audio")
            || ty.starts_with("video/")
            || ty.starts_with("audio/")
        {
            return;
        }
        if let Some(url) = attr_value(e, b"url").and_then(|u| normalize_image_url(&u)) {
            let width = attr_value(e, b"width")
                .and_then(|w| w.trim().parse::<u32>().ok())
                .unwrap_or(0);
            let replace = match &raw.media_image {
                None => true,
                Some((best_w, _)) => width > *best_w,
            };
            if replace {
                raw.media_image = Some((width, url));
            }
        }
        return;
    }

    if path.is_empty() && !is_media(name) && local == "enclosure" && raw.enclosure_image.is_none() {
        let ty = attr_value(e, b"type")
            .map(|t| t.trim().to_ascii_lowercase())
            .unwrap_or_default();
        if ty.starts_with("image/") {
            raw.enclosure_image = attr_value(e, b"url").and_then(|u| normalize_image_url(&u));
        }
    }
}

fn finalize(raw: RawItem, outlet: &Outlet, now: OffsetDateTime) -> Option<Item> {
    let url = raw
        .link_alt
        .or(raw.link_no_rel)
        .or_else(|| raw.link_text.as_deref().and_then(normalize_link_url))?;

    let published = [
        raw.pub_date.as_deref(),
        raw.published.as_deref(),
        raw.updated.as_deref(),
        raw.dc_date.as_deref(),
    ]
    .into_iter()
    .flatten()
    .find_map(parse_date)?;

    if published < now - MAX_AGE || published > now + MAX_FUTURE {
        return None;
    }
    let published = if published > now { now } else { published };

    let mut title = raw.title.as_deref().map(clean_text).unwrap_or_default();
    title = truncate_chars(&title, MAX_TITLE_CHARS);
    if title.is_empty() {
        return None;
    }

    if outlet.via_google {
        title = strip_google_outlet(&title).to_string();
        if title.split_whitespace().count() < 4 {
            return None;
        }
        return Some(Item {
            title,
            summary: String::new(),
            url,
            image_url: None,
            published,
        });
    }

    let mut summary = [
        raw.description.as_deref(),
        raw.summary.as_deref(),
        raw.content.as_deref(),
    ]
    .into_iter()
    .flatten()
    .map(clean_text)
    .find(|s| !s.is_empty())
    .unwrap_or_default();
    summary = truncate_chars(&summary, MAX_SUMMARY_CHARS);
    if summary == title {
        summary.clear();
    }

    let image_url = raw
        .media_image
        .map(|(_, u)| u)
        .or(raw.enclosure_image)
        .or_else(|| raw.description.as_deref().and_then(extract_img_src))
        .or_else(|| raw.content.as_deref().and_then(extract_img_src));

    Some(Item {
        title,
        summary,
        url,
        image_url,
        published,
    })
}

fn strip_google_outlet(title: &str) -> &str {
    match title.rsplit_once(" - ") {
        Some((head, _)) if !head.trim().is_empty() => head.trim(),
        _ => title.trim(),
    }
}

pub(crate) fn truncate_chars(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((idx, _)) => s[..idx].to_string(),
        None => s.to_string(),
    }
}

fn normalize_link_url(raw: &str) -> Option<String> {
    let decoded = decode_entities(raw);
    let mut url = Url::parse(decoded.trim()).ok()?;
    if url.scheme() == "http" {
        url.set_scheme("https").ok()?;
    }
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.host_str().is_none()
    {
        return None;
    }
    url.set_fragment(None);
    if url.query().is_some() {
        let kept: Vec<(String, String)> = url
            .query_pairs()
            .filter(|(k, _)| !k.to_ascii_lowercase().starts_with("utm_"))
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        if kept.is_empty() {
            url.set_query(None);
        } else {
            url.query_pairs_mut().clear().extend_pairs(kept);
        }
    }
    Some(url.into())
}

fn normalize_image_url(raw: &str) -> Option<String> {
    let decoded = decode_entities(raw);
    let mut url = Url::parse(decoded.trim()).ok()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.host_str().is_none()
    {
        return None;
    }
    if url
        .host_str()
        .is_some_and(|h| h.eq_ignore_ascii_case("ichef.bbci.co.uk"))
    {
        let path = url.path().to_string();
        if path.contains("/standard/240/") {
            url.set_path(&path.replace("/standard/240/", "/standard/976/"));
        }
    }
    Some(url.into())
}

fn clean_text(raw: &str) -> String {
    // Feeds occasionally double-encode entities (e.g. &amp;lt;p&amp;gt;).
    let decoded = decode_entities(&decode_entities(raw));
    let doc = Html::parse_fragment(&decoded);
    let mut out = String::new();
    let mut stack = vec![doc.tree.root()];
    while let Some(node) = stack.pop() {
        match node.value() {
            Node::Text(text) => {
                out.push_str(text);
            }
            Node::Element(el) => {
                let name = el.name();
                if matches!(name, "script" | "style" | "noscript" | "template") {
                    continue;
                }
                if matches!(
                    name,
                    "br" | "p"
                        | "div"
                        | "li"
                        | "tr"
                        | "td"
                        | "th"
                        | "h1"
                        | "h2"
                        | "h3"
                        | "h4"
                        | "h5"
                        | "h6"
                        | "blockquote"
                        | "section"
                        | "article"
                ) {
                    out.push(' ');
                }
            }
            _ => {}
        }
        let mut child = node.last_child();
        while let Some(c) = child {
            stack.push(c);
            child = c.prev_sibling();
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn extract_img_src(html: &str) -> Option<String> {
    let decoded = decode_entities(html);
    let doc = Html::parse_fragment(&decoded);
    let sel = Selector::parse("img[src]").ok()?;
    for el in doc.select(&sel) {
        if let Some(src) = el.value().attr("src") {
            if let Some(url) = normalize_image_url(src) {
                return Some(url);
            }
        }
    }
    None
}

fn decode_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let semi = after
            .bytes()
            .take(MAX_ENTITY_BYTES + 1)
            .position(|b| b == b';');
        if let Some(semi) = semi {
            let candidate = &after[..semi];
            if !candidate.is_empty() && !candidate.contains(['&', ' ', '\n', '\t', '<']) {
                if let Some(decoded) = resolve_entity(candidate) {
                    out.push_str(&decoded);
                    rest = &after[semi + 1..];
                    continue;
                }
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn resolve_entity(name: &str) -> Option<String> {
    if let Some(hex) = name.strip_prefix("#x").or_else(|| name.strip_prefix("#X")) {
        let code = u32::from_str_radix(hex, 16).ok()?;
        let ch = char::from_u32(code).filter(|&c| c != '\0')?;
        return Some(ch.to_string());
    }
    if let Some(dec) = name.strip_prefix('#') {
        let code = dec.parse::<u32>().ok()?;
        let ch = char::from_u32(code).filter(|&c| c != '\0')?;
        return Some(ch.to_string());
    }
    let s = match name {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => " ",
        "ndash" => "–",
        "mdash" => "—",
        "lsquo" => "‘",
        "rsquo" => "’",
        "ldquo" => "“",
        "rdquo" => "”",
        "hellip" => "…",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        "euro" => "€",
        "pound" => "£",
        "yen" => "¥",
        "cent" => "¢",
        "bull" => "•",
        "middot" => "·",
        "times" => "×",
        "divide" => "÷",
        "minus" => "−",
        _ => return None,
    };
    Some(s.to_string())
}

fn parse_date(raw: &str) -> Option<OffsetDateTime> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(dt) = OffsetDateTime::parse(s, &Rfc3339) {
        return Some(dt);
    }
    if let Ok(dt) = OffsetDateTime::parse(s, &Rfc2822) {
        return Some(dt);
    }
    parse_rfc2822_loose(s)
}

fn parse_rfc2822_loose(s: &str) -> Option<OffsetDateTime> {
    let body = match s.find(',') {
        Some(i) => s[i + 1..].trim(),
        None => s,
    };
    let parts: Vec<&str> = body.split_whitespace().collect();
    if parts.len() < 4 {
        return None;
    }
    let day = parts[0].parse::<u8>().ok()?;
    let month = parse_month(parts[1])?;
    let year_raw = parts[2].parse::<i32>().ok()?;
    let year = if parts[2].len() <= 2 && (0..=99).contains(&year_raw) {
        if year_raw < 50 {
            2000 + year_raw
        } else {
            1900 + year_raw
        }
    } else {
        year_raw
    };
    let time_parts: Vec<&str> = parts[3].split(':').collect();
    if time_parts.len() != 2 && time_parts.len() != 3 {
        return None;
    }
    let hour = time_parts[0].parse::<u8>().ok()?;
    let min = time_parts[1].parse::<u8>().ok()?;
    let sec = if time_parts.len() == 3 {
        time_parts[2].parse::<u8>().ok()?.min(59)
    } else {
        0
    };
    let offset = match parts.get(4) {
        Some(tz) => parse_tz(tz)?,
        None => UtcOffset::UTC,
    };
    let date = Date::from_calendar_date(year, month, day).ok()?;
    let time = Time::from_hms(hour, min, sec).ok()?;
    Some(PrimitiveDateTime::new(date, time).assume_offset(offset))
}

fn parse_month(s: &str) -> Option<Month> {
    if s.len() < 3 || !s.is_ascii() {
        return None;
    }
    match s[..3].to_ascii_lowercase().as_str() {
        "jan" => Some(Month::January),
        "feb" => Some(Month::February),
        "mar" => Some(Month::March),
        "apr" => Some(Month::April),
        "may" => Some(Month::May),
        "jun" => Some(Month::June),
        "jul" => Some(Month::July),
        "aug" => Some(Month::August),
        "sep" => Some(Month::September),
        "oct" => Some(Month::October),
        "nov" => Some(Month::November),
        "dec" => Some(Month::December),
        _ => None,
    }
}

fn parse_tz(tz: &str) -> Option<UtcOffset> {
    match tz.to_ascii_uppercase().as_str() {
        "GMT" | "UTC" | "UT" | "Z" => return Some(UtcOffset::UTC),
        "EST" => return UtcOffset::from_hms(-5, 0, 0).ok(),
        "EDT" => return UtcOffset::from_hms(-4, 0, 0).ok(),
        "CST" => return UtcOffset::from_hms(-6, 0, 0).ok(),
        "CDT" => return UtcOffset::from_hms(-5, 0, 0).ok(),
        "MST" => return UtcOffset::from_hms(-7, 0, 0).ok(),
        "MDT" => return UtcOffset::from_hms(-6, 0, 0).ok(),
        "PST" => return UtcOffset::from_hms(-8, 0, 0).ok(),
        "PDT" => return UtcOffset::from_hms(-7, 0, 0).ok(),
        _ => {}
    }
    let bytes = tz.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let sign: i8 = match bytes[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let rest = &tz[1..];
    if !rest.is_ascii() {
        return None;
    }
    let (h_str, m_str) = if rest.len() == 4 {
        (&rest[..2], &rest[2..4])
    } else if rest.len() == 5 && rest.as_bytes()[2] == b':' {
        (&rest[..2], &rest[3..5])
    } else {
        return None;
    };
    let h = h_str.parse::<i8>().ok()?;
    let m = m_str.parse::<i8>().ok()?;
    if h > 23 || m > 59 {
        return None;
    }
    UtcOffset::from_hms(sign * h, sign * m, 0).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::news::outlets::outlet;
    use time::macros::datetime;

    fn now() -> OffsetDateTime {
        datetime!(2027-01-01 00:00:00 UTC)
    }

    #[test]
    fn a_huge_feed_is_cut_to_the_limits() {
        let item = |i: usize, title: &str| {
            format!(
                "<item><title>{title}</title><link>https://e.example/{i}</link>\
                 <pubDate>Thu, 31 Dec 2026 22:00:00 GMT</pubDate></item>"
            )
        };
        let many: String = (0..MAX_ITEMS + 50).map(|i| item(i, "Story")).collect();
        let xml = format!("<rss><channel>{many}</channel></rss>");
        let bbc = outlet("bbc").unwrap();
        assert_eq!(parse(xml.as_bytes(), bbc, now()).len(), MAX_ITEMS);

        // A long run of ampersands must not take quadratic time.
        let long = format!(
            "<rss><channel><item><title><![CDATA[{}é]]></title><link>https://e.example/x</link>\
             <pubDate>Thu, 31 Dec 2026 22:00:00 GMT</pubDate></item></channel></rss>",
            "&".repeat(5_000_000)
        );
        let started = std::time::Instant::now();
        let items = parse(long.as_bytes(), bbc, now());
        assert_eq!(items[0].title.chars().count(), MAX_TITLE_CHARS);
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn parses_rss2_with_cdata_media_isolation_and_url_cleanup() {
        let xml = br#"<?xml version="1.0" encoding="UTF-8"?>
        <rss version="2.0" xmlns:media="http://search.yahoo.com/mrss/">
          <channel>
            <title>Channel</title>
            <item>
              <title><![CDATA[Tom &amp;amp; Jerry &lt;em&gt;news&lt;/em&gt;]]></title>
              <media:title>Wrong media title</media:title>
              <media:description>Wrong media desc</media:description>
              <image><title>Nested image title</title></image>
              <source url="https://example.com"><title>Nested source title</title></source>
              <link>http://example.com/story?utm_source=rss&amp;id=42&amp;utm_medium=feed#frag</link>
              <description>&amp;lt;p&amp;gt;Hello &amp;amp;amp; world&amp;lt;/p&amp;gt;&lt;p&gt;Second&lt;/p&gt;</description>
              <pubDate>Thu, 31 Dec 2026 22:00:00 GMT</pubDate>
              <media:content url="https://ichef.bbci.co.uk/news/standard/240/small.jpg" width="240" medium="image"/>
              <media:thumbnail url="https://ichef.bbci.co.uk/news/standard/240/large.jpg" width="640"/>
              <media:content url="https://example.com/video.mp4" width="1920" medium="video"/>
              <media:content url="https://example.com/audio.mp3" width="2048" type="audio/mpeg"/>
            </item>
          </channel>
        </rss>"#;

        let items = parse(xml, outlet("bbc").unwrap(), now());
        assert_eq!(items.len(), 1);
        let item = &items[0];
        assert_eq!(item.title, "Tom & Jerry news");
        assert_eq!(item.summary, "Hello & world Second");
        assert_eq!(item.url, "https://example.com/story?id=42");
        assert_eq!(
            item.image_url.as_deref(),
            Some("https://ichef.bbci.co.uk/news/standard/976/large.jpg")
        );
        assert_eq!(item.published, datetime!(2026-12-31 22:00:00 UTC));
    }

    #[test]
    fn parses_rdf_dc_date_and_enclosure_and_img_fallback() {
        let xml = br#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns:dc="http://purl.org/dc/elements/1.1/">
          <item>
            <title>RDF Headline</title>
            <link>https://dw.example/a</link>
            <description><![CDATA[<img src="https://img.example/inline.png"/> Body text]]></description>
            <dc:date>2026-12-31T20:00:00Z</dc:date>
          </item>
          <item>
            <title>Enclosure Headline</title>
            <link>https://dw.example/b</link>
            <description>Enclosure Headline</description>
            <dc:date>2026-12-31T21:00:00Z</dc:date>
            <enclosure url="https://img.example/enc.jpg" type="image/jpeg"/>
          </item>
        </rdf:RDF>"#;

        let items = parse(xml, outlet("dw").unwrap(), now());
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].summary, "Body text");
        assert_eq!(
            items[0].image_url.as_deref(),
            Some("https://img.example/inline.png")
        );
        // Summary equal to title is cleared.
        assert_eq!(items[1].summary, "");
        assert_eq!(
            items[1].image_url.as_deref(),
            Some("https://img.example/enc.jpg")
        );
    }

    #[test]
    fn parses_atom_prefers_alternate_link_and_published_over_updated() {
        let xml = br#"<feed xmlns="http://www.w3.org/2005/Atom">
          <entry>
            <title>Atom Entry</title>
            <link rel="self" href="https://example.com/self"/>
            <link href="https://example.com/no-rel"/>
            <link rel="alternate" href="https://example.com/alt"/>
            <published>2026-12-31T18:00:00Z</published>
            <updated>2026-12-31T23:00:00Z</updated>
            <content type="html">&lt;p&gt;Content body&lt;/p&gt;</content>
          </entry>
          <entry>
            <title>No Rel Entry</title>
            <link href="https://example.com/only-norel"/>
            <updated>2026-12-31T22:00:00Z</updated>
            <summary>Atom summary</summary>
          </entry>
        </feed>"#;

        let items = parse(xml, outlet("register").unwrap(), now());
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].url, "https://example.com/alt");
        assert_eq!(items[0].published, datetime!(2026-12-31 18:00:00 UTC));
        assert_eq!(items[0].summary, "Content body");
        assert_eq!(items[1].url, "https://example.com/only-norel");
        assert_eq!(items[1].summary, "Atom summary");
    }

    #[test]
    fn handles_date_variants_window_and_clamping() {
        let xml = br#"<rss version="2.0"><channel>
          <item>
            <title>No seconds</title>
            <link>https://example.com/1</link>
            <pubDate>Fri, 01 Jan 2027 00:15 +0600</pubDate>
          </item>
          <item>
            <title>EST two-digit year</title>
            <link>https://example.com/2</link>
            <pubDate>Thu, 31 Dec 26 18:00:00 EST</pubDate>
          </item>
          <item>
            <title>Slightly future</title>
            <link>https://example.com/3</link>
            <pubDate>Fri, 01 Jan 2027 01:00:00 UTC</pubDate>
          </item>
          <item>
            <title>Too far future</title>
            <link>https://example.com/4</link>
            <pubDate>Fri, 01 Jan 2027 03:00:00 UTC</pubDate>
          </item>
          <item>
            <title>Too old</title>
            <link>https://example.com/5</link>
            <pubDate>Thu, 24 Dec 2026 23:00:00 UTC</pubDate>
          </item>
          <item>
            <title>No date</title>
            <link>https://example.com/6</link>
          </item>
          <item>
            <title>No link</title>
            <pubDate>Thu, 31 Dec 2026 23:00:00 UTC</pubDate>
          </item>
        </channel></rss>"#;

        let items = parse(xml, outlet("bbc").unwrap(), now());
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].published, datetime!(2026-12-31 18:15:00 UTC));
        assert_eq!(items[1].published, datetime!(2026-12-31 23:00:00 UTC));
        assert_eq!(items[2].published, now());
    }

    #[test]
    fn applies_via_google_rules() {
        let xml = br#"<rss version="2.0"><channel>
          <item>
            <title>Global central banks hold rates steady - Reuters</title>
            <link>https://news.google.com/rss/articles/1</link>
            <description>Ignored summary</description>
            <media:thumbnail url="https://img.example/ignored.jpg" width="800"/>
            <pubDate>Thu, 31 Dec 2026 22:00:00 UTC</pubDate>
          </item>
          <item>
            <title>World News - Reuters</title>
            <link>https://news.google.com/rss/articles/2</link>
            <pubDate>Thu, 31 Dec 2026 22:00:00 UTC</pubDate>
          </item>
        </channel></rss>"#;

        let items = parse(xml, outlet("reuters").unwrap(), now());
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Global central banks hold rates steady");
        assert_eq!(items[0].summary, "");
        assert_eq!(items[0].image_url, None);
    }

    #[test]
    fn truncates_summary_on_char_boundary() {
        let long = "é".repeat(MAX_SUMMARY_CHARS + 50);
        let xml = format!(
            r#"<rss version="2.0"><channel><item>
            <title>Title</title>
            <link>https://example.com/long</link>
            <description>{long}</description>
            <pubDate>Thu, 31 Dec 2026 22:00:00 UTC</pubDate>
            </item></channel></rss>"#
        );
        let items = parse(xml.as_bytes(), outlet("bbc").unwrap(), now());
        assert_eq!(items[0].summary.chars().count(), MAX_SUMMARY_CHARS);
    }

    #[test]
    fn returns_items_read_before_truncated_xml() {
        let xml = br#"<rss version="2.0"><channel>
          <item>
            <title>First complete item</title>
            <link>https://example.com/1</link>
            <pubDate>Thu, 31 Dec 2026 22:00:00 UTC</pubDate>
          </item>
          <item>
            <title>Truncated item"#;
        let items = parse(xml, outlet("bbc").unwrap(), now());
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "First complete item");
    }

    #[test]
    fn rejects_non_https_image_urls() {
        let xml = br#"<rss version="2.0"><channel>
          <item>
            <title>Image scheme</title>
            <link>https://example.com/1</link>
            <media:thumbnail url="http://example.com/insecure.jpg" width="600"/>
            <pubDate>Thu, 31 Dec 2026 22:00:00 UTC</pubDate>
          </item>
        </channel></rss>"#;
        let items = parse(xml, outlet("bbc").unwrap(), now());
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].image_url, None);
    }

    #[test]
    fn title_with_a_nested_link_and_image_in_the_content() {
        let xml = r#"<rss><channel><item>
            <title><a href="/x" hreflang="en">Nine rescued from river</a></title>
            <image><title>Logo</title></image>
            <link>https://example.com/a</link>
            <description>All are safe.</description>
            <pubDate>Thu, 31 Dec 26 22:48:57 +0600 </pubDate>
            <content:encoded><![CDATA[<img src='https://img.example.com/a.jpg' alt=''/>]]></content:encoded>
            </item></channel></rss>"#;
        let now = time::macros::datetime!(2027-01-01 00:00:00 UTC);
        let items = parse(
            xml.as_bytes(),
            super::super::outlets::outlet("daily-star").unwrap(),
            now,
        );
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Nine rescued from river");
        assert_eq!(items[0].summary, "All are safe.");
        assert_eq!(
            items[0].image_url.as_deref(),
            Some("https://img.example.com/a.jpg")
        );
    }
}
