//! Which category a story belongs to. A feed only says where an article was
//! found: a Dhaka paper's feed carries world news, a tech site's carries film
//! trailers. Applied when stories are read, so stored ones are sorted too.

use super::outlets::Topic;

const BANGLADESH_OUTLETS: &[&str] = &[
    "daily-star",
    "dhaka-tribune",
    "tbs",
    "prothom-alo",
    "bdnews24",
];

const BANGLADESH_WORDS: &[&str] = &[
    "bangladesh",
    "bangladeshi",
    "dhaka",
    "chattogram",
    "chittagong",
    "sylhet",
    "khulna",
    "rajshahi",
    "rohingya",
    "hasina",
    "tarique",
    "yunus",
    "awami",
    "bnp",
    "jamaat",
];

const LLM_WORDS: &[&str] = &[
    "local llm",
    "local llms",
    "local model",
    "local models",
    "llama.cpp",
    "ollama",
    "gguf",
    "lm studio",
    "vllm",
    "open-weight",
    "open weight",
    "open weights",
];

const HARDWARE_WORDS: &[&str] = &[
    "gpu",
    "gpus",
    "cpu",
    "cpus",
    "graphics card",
    "graphics cards",
    "geforce",
    "radeon",
    "rtx",
    "ryzen",
    "threadripper",
    "epyc",
    "xeon",
    "nvidia",
    "amd",
    "intel",
    "chip",
    "chips",
    "chipmaker",
    "semiconductor",
    "semiconductors",
    "tsmc",
    "processor",
    "processors",
];

const QUANTUM_WORDS: &[&str] = &["quantum", "qubit", "qubits"];

const RESEARCH_WORDS: &[&str] = &["breakthrough", "breakthroughs", "researchers", "scientists"];

const AI_WORDS: &[&str] = &[
    "ai",
    "a.i",
    "artificial intelligence",
    "machine learning",
    "deep learning",
    "neural",
    "llm",
    "llms",
    "chatbot",
    "chatbots",
    "openai",
    "anthropic",
    "chatgpt",
    "claude",
    "gemini",
    "deepmind",
    "agentic",
];

const SHOWBIZ_WORDS: &[&str] = &[
    "trailer",
    "movie",
    "movies",
    "film",
    "films",
    "box office",
    "album",
    "actor",
    "actress",
    "drama",
    "dramas",
    "episode",
    "anime",
    "netflix",
    "hbo",
    "disney",
    "marvel",
    "star wars",
];

/// Whole words only, so "ai" is not found in "said".
fn mentions(title: &str, words: &[&str]) -> bool {
    let spaced: String = title
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                ' '
            }
        })
        .collect();
    let spaced = format!(
        " {} ",
        spaced
            .split_whitespace()
            .map(|w| w.trim_matches('.'))
            .collect::<Vec<_>>()
            .join(" ")
    );
    words.iter().any(|w| spaced.contains(&format!(" {w} ")))
}

fn sections(url: &str) -> Vec<String> {
    let Ok(url) = reqwest::Url::parse(url) else {
        return Vec::new();
    };
    url.path_segments()
        .map(|s| s.map(str::to_lowercase).collect())
        .unwrap_or_default()
}

/// Coupon and promo-code pages that tech sites publish between their stories.
pub fn is_advert(title: &str, url: &str) -> bool {
    mentions(
        title,
        &[
            "promo code",
            "promo codes",
            "coupon",
            "coupons",
            "discount code",
            "discount codes",
        ],
    ) || sections(url)
        .iter()
        .any(|s| s.contains("promo-code") || s.contains("coupon"))
}

pub fn article_topic(feed: Topic, outlet: &str, url: &str, title: &str) -> Topic {
    let path = sections(url);
    let in_section = |names: &[&str]| path.iter().any(|s| names.contains(&s.as_str()));
    if in_section(&["sport", "sports", "football", "cricket"]) {
        return Topic::Sports;
    }
    if in_section(&[
        "entertainment",
        "showtime",
        "splash",
        "culture",
        "film",
        "music",
        "tv-and-radio",
        "movies",
    ]) {
        return Topic::Entertainment;
    }
    if BANGLADESH_OUTLETS.contains(&outlet) && feed == Topic::Bangladesh {
        if in_section(&["world", "international", "worldbiz"]) {
            return Topic::World;
        }
        if in_section(&["business", "economy"]) {
            return Topic::Business;
        }
    }
    if matches!(feed, Topic::Bangladesh | Topic::World) {
        return feed;
    }
    if feed == Topic::Technology && mentions(title, SHOWBIZ_WORDS) {
        return Topic::Entertainment;
    }
    if mentions(title, LLM_WORDS) {
        return Topic::Llm;
    }
    if mentions(title, QUANTUM_WORDS) {
        return Topic::Quantum;
    }
    if matches!(feed, Topic::Technology | Topic::Business) {
        if mentions(title, HARDWARE_WORDS) {
            return Topic::Hardware;
        }
        if mentions(title, AI_WORDS) {
            return Topic::Ai;
        }
    }
    if feed == Topic::Technology && mentions(title, RESEARCH_WORDS) {
        return Topic::Research;
    }
    feed
}

/// The story's tag and every category in it, from `(topic, outlet, url, title)`
/// of its articles.
pub fn story_topics(articles: &[(Topic, &str, &str, &str)]) -> (Topic, Vec<Topic>) {
    let about_bangladesh = articles.iter().any(|&(_, outlet, url, title)| {
        mentions(title, BANGLADESH_WORDS)
            || (BANGLADESH_OUTLETS.contains(&outlet)
                && sections(url)
                    .iter()
                    .any(|s| s == "bangladesh" || s == "foreign-policy"))
    });
    let foreign = articles
        .iter()
        .any(|&(_, outlet, _, _)| !BANGLADESH_OUTLETS.contains(&outlet));
    let mut counts = [0usize; Topic::ALL.len()];
    for &(feed, outlet, url, title) in articles {
        let topic = article_topic(feed, outlet, url, title);
        // A Dhaka paper passing on world news does not make it Bangladesh news.
        if topic == Topic::Bangladesh && foreign && !about_bangladesh {
            continue;
        }
        counts[index(topic)] += 1;
    }
    if about_bangladesh {
        counts[index(Topic::Bangladesh)] += 1;
    }
    let topics: Vec<Topic> = Topic::ALL
        .into_iter()
        .filter(|&t| counts[index(t)] > 0)
        .collect();
    // One article in a narrow category says more than many in a broad one.
    let narrow = [
        Topic::Entertainment,
        Topic::Sports,
        Topic::Llm,
        Topic::Quantum,
        Topic::Hardware,
        Topic::Research,
        Topic::Ai,
    ];
    let tag = about_bangladesh
        .then_some(Topic::Bangladesh)
        .or_else(|| narrow.into_iter().find(|t| topics.contains(t)))
        .or_else(|| {
            topics
                .iter()
                .copied()
                .rev()
                .max_by_key(|&t| counts[index(t)])
        })
        .unwrap_or(Topic::World);
    (tag, topics)
}

fn index(topic: Topic) -> usize {
    Topic::ALL.iter().position(|&t| t == topic).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_news_from_a_dhaka_paper_is_not_bangladesh_news() {
        let (tag, topics) = story_topics(&[
            (
                Topic::Bangladesh,
                "dhaka-tribune",
                "https://x.com/a/1",
                "Avalanche in Kashmir kills 28",
            ),
            (
                Topic::World,
                "bbc",
                "https://bbc.com/news/2",
                "Dozens dead after Kashmir avalanche",
            ),
        ]);
        assert_eq!((tag, topics), (Topic::World, vec![Topic::World]));
        let (tag, _) = story_topics(&[
            (
                Topic::Bangladesh,
                "daily-star",
                "https://x.com/a",
                "Dhaka responds to Delhi",
            ),
            (
                Topic::World,
                "bbc",
                "https://bbc.com/news/2",
                "Delhi row grows",
            ),
        ]);
        assert_eq!(tag, Topic::Bangladesh);
    }

    #[test]
    fn tech_feeds_are_split_by_what_the_article_is_about() {
        let tag = |url, title| article_topic(Topic::Technology, "ars", url, title);
        assert_eq!(
            tag("https://a.com/culture/x", "Ahsoka"),
            Topic::Entertainment
        );
        assert_eq!(
            tag("https://a.com/x", "Disney trailer drops"),
            Topic::Entertainment
        );
        assert_eq!(
            tag("https://a.com/x", "Running local LLMs on one GPU"),
            Topic::Llm
        );
        assert_eq!(
            tag("https://a.com/x", "Nvidia shows a new card"),
            Topic::Hardware
        );
        assert_eq!(tag("https://a.com/x", "How A.I. changes work"), Topic::Ai);
        assert_eq!(tag("https://a.com/x", "A 1,000 qubit chip"), Topic::Quantum);
        assert_eq!(
            tag("https://a.com/x", "Scientists grow a new battery"),
            Topic::Research
        );
        assert_eq!(
            tag("https://a.com/x", "She said the rain stopped"),
            Topic::Technology
        );
        assert!(is_advert(
            "Dell Coupon Codes: 20% Off",
            "https://w.com/story/x"
        ));
    }
}
