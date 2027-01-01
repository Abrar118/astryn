use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lean {
    Left,
    Centre,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Topic {
    Bangladesh,
    World,
    Technology,
    Business,
    Ai,
    Llm,
    Hardware,
    Quantum,
    Research,
    Sports,
    Entertainment,
}

impl Topic {
    pub const ALL: [Topic; 11] = [
        Topic::Bangladesh,
        Topic::World,
        Topic::Technology,
        Topic::Business,
        Topic::Ai,
        Topic::Llm,
        Topic::Hardware,
        Topic::Quantum,
        Topic::Research,
        Topic::Sports,
        Topic::Entertainment,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Topic::Bangladesh => "bangladesh",
            Topic::World => "world",
            Topic::Technology => "technology",
            Topic::Business => "business",
            Topic::Ai => "ai",
            Topic::Llm => "llm",
            Topic::Hardware => "hardware",
            Topic::Quantum => "quantum",
            Topic::Research => "research",
            Topic::Sports => "sports",
            Topic::Entertainment => "entertainment",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "bangladesh" => Some(Topic::Bangladesh),
            "world" => Some(Topic::World),
            "technology" => Some(Topic::Technology),
            "business" => Some(Topic::Business),
            "ai" => Some(Topic::Ai),
            "llm" => Some(Topic::Llm),
            "hardware" => Some(Topic::Hardware),
            "quantum" => Some(Topic::Quantum),
            "research" => Some(Topic::Research),
            "sports" => Some(Topic::Sports),
            "entertainment" => Some(Topic::Entertainment),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outlet {
    pub id: &'static str,
    pub name: &'static str,
    pub lean: Option<Lean>,
    pub note: &'static str,
    pub via_google: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Feed {
    pub outlet: &'static str,
    pub topic: Topic,
    pub url: &'static str,
}

/// Leans are rough, from common US media-rating lists; "none" means not rated, never "neutral".
pub const OUTLETS: &[Outlet] = &[
    Outlet {
        id: "daily-star",
        name: "The Daily Star",
        lean: None,
        note: "Bangladeshi newspaper",
        via_google: false,
    },
    Outlet {
        id: "dhaka-tribune",
        name: "Dhaka Tribune",
        lean: None,
        note: "Bangladeshi newspaper",
        via_google: false,
    },
    Outlet {
        id: "tbs",
        name: "The Business Standard",
        lean: None,
        note: "Bangladeshi business newspaper",
        via_google: false,
    },
    Outlet {
        id: "prothom-alo",
        name: "Prothom Alo English",
        lean: None,
        note: "Bangladeshi newspaper",
        via_google: false,
    },
    Outlet {
        id: "bdnews24",
        name: "bdnews24",
        lean: None,
        note: "Bangladeshi news site",
        via_google: true,
    },
    Outlet {
        id: "bbc",
        name: "BBC",
        lean: Some(Lean::Centre),
        note: "British public broadcaster",
        via_google: false,
    },
    Outlet {
        id: "al-jazeera",
        name: "Al Jazeera",
        lean: Some(Lean::Centre),
        note: "Qatari state-funded broadcaster",
        via_google: false,
    },
    Outlet {
        id: "guardian",
        name: "The Guardian",
        lean: Some(Lean::Left),
        note: "British newspaper",
        via_google: false,
    },
    Outlet {
        id: "nyt",
        name: "New York Times",
        lean: Some(Lean::Left),
        note: "US newspaper",
        via_google: false,
    },
    Outlet {
        id: "npr",
        name: "NPR",
        lean: Some(Lean::Left),
        note: "US public radio",
        via_google: false,
    },
    Outlet {
        id: "dw",
        name: "DW",
        lean: Some(Lean::Centre),
        note: "German public broadcaster",
        via_google: false,
    },
    Outlet {
        id: "france24",
        name: "France 24",
        lean: Some(Lean::Centre),
        note: "French public broadcaster",
        via_google: false,
    },
    Outlet {
        id: "reuters",
        name: "Reuters",
        lean: Some(Lean::Centre),
        note: "News agency",
        via_google: true,
    },
    Outlet {
        id: "ap",
        name: "AP",
        lean: Some(Lean::Centre),
        note: "News agency",
        via_google: true,
    },
    Outlet {
        id: "wsj",
        name: "Wall Street Journal",
        lean: Some(Lean::Right),
        note: "US business newspaper",
        via_google: false,
    },
    Outlet {
        id: "fox",
        name: "Fox News",
        lean: Some(Lean::Right),
        note: "US cable news",
        via_google: false,
    },
    Outlet {
        id: "the-hindu",
        name: "The Hindu",
        lean: None,
        note: "Indian newspaper",
        via_google: false,
    },
    Outlet {
        id: "scmp",
        name: "South China Morning Post",
        lean: Some(Lean::Centre),
        note: "Hong Kong newspaper",
        via_google: false,
    },
    Outlet {
        id: "ars",
        name: "Ars Technica",
        lean: Some(Lean::Centre),
        note: "Technology site",
        via_google: false,
    },
    Outlet {
        id: "verge",
        name: "The Verge",
        lean: Some(Lean::Left),
        note: "Technology site",
        via_google: false,
    },
    Outlet {
        id: "techcrunch",
        name: "TechCrunch",
        lean: Some(Lean::Centre),
        note: "Technology site",
        via_google: false,
    },
    Outlet {
        id: "wired",
        name: "Wired",
        lean: Some(Lean::Left),
        note: "Technology magazine",
        via_google: false,
    },
    Outlet {
        id: "engadget",
        name: "Engadget",
        lean: None,
        note: "Technology site",
        via_google: false,
    },
    Outlet {
        id: "register",
        name: "The Register",
        lean: None,
        note: "Technology site",
        via_google: false,
    },
    Outlet {
        id: "ft",
        name: "Financial Times",
        lean: Some(Lean::Centre),
        note: "British business newspaper",
        via_google: false,
    },
    Outlet {
        id: "marketwatch",
        name: "MarketWatch",
        lean: None,
        note: "US markets site",
        via_google: false,
    },
    Outlet {
        id: "ars-ai",
        name: "Ars Technica AI",
        lean: None,
        note: "Tech site, AI section",
        via_google: false,
    },
    Outlet {
        id: "register-ai",
        name: "The Register AI",
        lean: None,
        note: "Tech site, AI section",
        via_google: false,
    },
    Outlet {
        id: "openai",
        name: "OpenAI",
        lean: None,
        note: "The company's own announcements",
        via_google: false,
    },
    Outlet {
        id: "huggingface",
        name: "Hugging Face",
        lean: None,
        note: "Model hub's own blog",
        via_google: false,
    },
    Outlet {
        id: "willison",
        name: "Simon Willison",
        lean: None,
        note: "Developer's blog on LLMs and agents",
        via_google: false,
    },
    Outlet {
        id: "google-research",
        name: "Google Research",
        lean: None,
        note: "The company's own research blog",
        via_google: false,
    },
    Outlet {
        id: "mit-news",
        name: "MIT News",
        lean: None,
        note: "University news on AI research",
        via_google: false,
    },
    Outlet {
        id: "toms-hardware",
        name: "Tom's Hardware",
        lean: None,
        note: "Hardware site",
        via_google: false,
    },
    Outlet {
        id: "techpowerup",
        name: "TechPowerUp",
        lean: None,
        note: "Hardware site",
        via_google: false,
    },
    Outlet {
        id: "phoronix",
        name: "Phoronix",
        lean: None,
        note: "Linux and hardware site",
        via_google: false,
    },
    Outlet {
        id: "tech-review",
        name: "MIT Technology Review",
        lean: None,
        note: "University-owned tech magazine",
        via_google: false,
    },
    Outlet {
        id: "the-decoder",
        name: "The Decoder",
        lean: None,
        note: "AI news site",
        via_google: false,
    },
    Outlet {
        id: "quantum-insider",
        name: "The Quantum Insider",
        lean: None,
        note: "Quantum computing news site",
        via_google: false,
    },
    Outlet {
        id: "physorg",
        name: "Phys.org",
        lean: None,
        note: "Science news site",
        via_google: false,
    },
    Outlet {
        id: "science-daily",
        name: "ScienceDaily",
        lean: None,
        note: "Research press releases",
        via_google: false,
    },
    Outlet {
        id: "quanta",
        name: "Quanta Magazine",
        lean: None,
        note: "Science magazine",
        via_google: false,
    },
    Outlet {
        id: "nature",
        name: "Nature",
        lean: None,
        note: "Scientific journal",
        via_google: false,
    },
    Outlet {
        id: "science-news",
        name: "Science News",
        lean: None,
        note: "Science magazine",
        via_google: false,
    },
    Outlet {
        id: "ieee-spectrum",
        name: "IEEE Spectrum",
        lean: None,
        note: "Engineering society magazine",
        via_google: false,
    },
    Outlet {
        id: "cnbc-tech",
        name: "CNBC Tech",
        lean: None,
        note: "US business news, tech section",
        via_google: false,
    },
    Outlet {
        id: "semi-engineering",
        name: "Semiconductor Engineering",
        lean: None,
        note: "Chip industry site",
        via_google: false,
    },
    Outlet {
        id: "ee-times",
        name: "EE Times",
        lean: None,
        note: "Electronics industry site",
        via_google: false,
    },
];

pub const FEEDS: &[Feed] = &[
    // Bangladesh
    Feed {
        outlet: "daily-star",
        topic: Topic::Bangladesh,
        url: "https://www.thedailystar.net/news/bangladesh/rss.xml",
    },
    Feed {
        outlet: "dhaka-tribune",
        topic: Topic::Bangladesh,
        url: "https://www.dhakatribune.com/feed/",
    },
    Feed {
        outlet: "tbs",
        topic: Topic::Bangladesh,
        url: "https://www.tbsnews.net/top-news/rss.xml",
    },
    Feed {
        outlet: "tbs",
        topic: Topic::Bangladesh,
        url: "https://www.tbsnews.net/bangladesh/rss.xml",
    },
    Feed {
        outlet: "prothom-alo",
        topic: Topic::Bangladesh,
        url: "https://en.prothomalo.com/feed",
    },
    Feed {
        outlet: "bdnews24",
        topic: Topic::Bangladesh,
        url: "https://news.google.com/rss/search?q=site:bdnews24.com+when:1d&hl=en-US&gl=US&ceid=US:en",
    },
    // World
    Feed {
        outlet: "bbc",
        topic: Topic::World,
        url: "https://feeds.bbci.co.uk/news/world/rss.xml",
    },
    Feed {
        outlet: "al-jazeera",
        topic: Topic::World,
        url: "https://www.aljazeera.com/xml/rss/all.xml",
    },
    Feed {
        outlet: "guardian",
        topic: Topic::World,
        url: "https://www.theguardian.com/world/rss",
    },
    Feed {
        outlet: "nyt",
        topic: Topic::World,
        url: "https://rss.nytimes.com/services/xml/rss/nyt/World.xml",
    },
    Feed {
        outlet: "npr",
        topic: Topic::World,
        url: "https://feeds.npr.org/1004/rss.xml",
    },
    Feed {
        outlet: "dw",
        topic: Topic::World,
        url: "https://rss.dw.com/rdf/rss-en-world",
    },
    Feed {
        outlet: "france24",
        topic: Topic::World,
        url: "https://www.france24.com/en/rss",
    },
    Feed {
        outlet: "reuters",
        topic: Topic::World,
        url: "https://news.google.com/rss/search?q=site:reuters.com+when:1d&hl=en-US&gl=US&ceid=US:en",
    },
    Feed {
        outlet: "ap",
        topic: Topic::World,
        url: "https://news.google.com/rss/search?q=site:apnews.com+when:1d&hl=en-US&gl=US&ceid=US:en",
    },
    Feed {
        outlet: "wsj",
        topic: Topic::World,
        url: "https://feeds.content.dowjones.io/public/rss/RSSWorldNews",
    },
    Feed {
        outlet: "fox",
        topic: Topic::World,
        url: "https://moxie.foxnews.com/google-publisher/world.xml",
    },
    Feed {
        outlet: "the-hindu",
        topic: Topic::World,
        url: "https://www.thehindu.com/news/international/feeder/default.rss",
    },
    Feed {
        outlet: "scmp",
        topic: Topic::World,
        url: "https://www.scmp.com/rss/91/feed",
    },
    // Technology
    Feed {
        outlet: "bbc",
        topic: Topic::Technology,
        url: "https://feeds.bbci.co.uk/news/technology/rss.xml",
    },
    Feed {
        outlet: "guardian",
        topic: Topic::Technology,
        url: "https://www.theguardian.com/uk/technology/rss",
    },
    Feed {
        outlet: "nyt",
        topic: Topic::Technology,
        url: "https://rss.nytimes.com/services/xml/rss/nyt/Technology.xml",
    },
    Feed {
        outlet: "ars",
        topic: Topic::Technology,
        url: "https://feeds.arstechnica.com/arstechnica/index",
    },
    Feed {
        outlet: "verge",
        topic: Topic::Technology,
        url: "https://www.theverge.com/rss/index.xml",
    },
    Feed {
        outlet: "techcrunch",
        topic: Topic::Technology,
        url: "https://techcrunch.com/feed/",
    },
    Feed {
        outlet: "wired",
        topic: Topic::Technology,
        url: "https://www.wired.com/feed/rss",
    },
    Feed {
        outlet: "engadget",
        topic: Topic::Technology,
        url: "https://www.engadget.com/rss.xml",
    },
    Feed {
        outlet: "register",
        topic: Topic::Technology,
        url: "https://www.theregister.com/headlines.atom",
    },
    // Business
    Feed {
        outlet: "bbc",
        topic: Topic::Business,
        url: "https://feeds.bbci.co.uk/news/business/rss.xml",
    },
    Feed {
        outlet: "guardian",
        topic: Topic::Business,
        url: "https://www.theguardian.com/uk/business/rss",
    },
    Feed {
        outlet: "nyt",
        topic: Topic::Business,
        url: "https://rss.nytimes.com/services/xml/rss/nyt/Business.xml",
    },
    Feed {
        outlet: "ft",
        topic: Topic::Business,
        url: "https://www.ft.com/rss/home",
    },
    Feed {
        outlet: "marketwatch",
        topic: Topic::Business,
        url: "https://feeds.content.dowjones.io/public/rss/mw_topstories",
    },
    Feed {
        outlet: "daily-star",
        topic: Topic::Business,
        url: "https://www.thedailystar.net/business/rss.xml",
    },
    Feed {
        outlet: "tbs",
        topic: Topic::Business,
        url: "https://www.tbsnews.net/economy/rss.xml",
    },
    Feed {
        outlet: "ars-ai",
        topic: Topic::Ai,
        url: "https://arstechnica.com/ai/feed/",
    },
    Feed {
        outlet: "register-ai",
        topic: Topic::Ai,
        url: "https://www.theregister.com/software/ai_ml/headlines.atom",
    },
    Feed {
        outlet: "openai",
        topic: Topic::Ai,
        url: "https://openai.com/news/rss.xml",
    },
    Feed {
        outlet: "huggingface",
        topic: Topic::Llm,
        url: "https://huggingface.co/blog/feed.xml",
    },
    Feed {
        outlet: "willison",
        topic: Topic::Llm,
        url: "https://simonwillison.net/atom/everything/",
    },
    Feed {
        outlet: "google-research",
        topic: Topic::Research,
        url: "https://research.google/blog/rss/",
    },
    Feed {
        outlet: "mit-news",
        topic: Topic::Research,
        url: "https://news.mit.edu/topic/mitartificial-intelligence2-rss.xml",
    },
    Feed {
        outlet: "toms-hardware",
        topic: Topic::Hardware,
        url: "https://www.tomshardware.com/feeds/all",
    },
    Feed {
        outlet: "techpowerup",
        topic: Topic::Hardware,
        url: "https://www.techpowerup.com/rss/news",
    },
    Feed {
        outlet: "phoronix",
        topic: Topic::Hardware,
        url: "https://www.phoronix.com/rss.php",
    },
    Feed {
        outlet: "tech-review",
        topic: Topic::Ai,
        url: "https://www.technologyreview.com/feed/",
    },
    Feed {
        outlet: "the-decoder",
        topic: Topic::Ai,
        url: "https://the-decoder.com/feed/",
    },
    Feed {
        outlet: "quantum-insider",
        topic: Topic::Quantum,
        url: "https://thequantuminsider.com/feed/",
    },
    Feed {
        outlet: "physorg",
        topic: Topic::Quantum,
        url: "https://phys.org/rss-feed/physics-news/quantum-physics/",
    },
    Feed {
        outlet: "science-daily",
        topic: Topic::Quantum,
        url: "https://www.sciencedaily.com/rss/computers_math/quantum_computers.xml",
    },
    Feed {
        outlet: "quanta",
        topic: Topic::Research,
        url: "https://www.quantamagazine.org/feed/",
    },
    Feed {
        outlet: "nature",
        topic: Topic::Research,
        url: "https://www.nature.com/nature.rss",
    },
    Feed {
        outlet: "science-news",
        topic: Topic::Research,
        url: "https://www.sciencenews.org/feed",
    },
    Feed {
        outlet: "ieee-spectrum",
        topic: Topic::Technology,
        url: "https://spectrum.ieee.org/feeds/feed.rss",
    },
    Feed {
        outlet: "cnbc-tech",
        topic: Topic::Technology,
        url: "https://www.cnbc.com/id/19854910/device/rss/rss.html",
    },
    Feed {
        outlet: "semi-engineering",
        topic: Topic::Hardware,
        url: "https://semiengineering.com/feed/",
    },
    Feed {
        outlet: "ee-times",
        topic: Topic::Hardware,
        url: "https://www.eetimes.com/feed/",
    },
    Feed {
        outlet: "science-daily",
        topic: Topic::Ai,
        url: "https://www.sciencedaily.com/rss/computers_math/artificial_intelligence.xml",
    },
    Feed {
        outlet: "mit-news",
        topic: Topic::Research,
        url: "https://news.mit.edu/rss/research",
    },
];

pub fn outlet(id: &str) -> Option<&'static Outlet> {
    OUTLETS.iter().find(|o| o.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn feeds_reference_known_https_unique_urls_and_cover_every_outlet() {
        let mut urls = HashSet::new();
        let mut seen_outlets = HashSet::new();
        for f in FEEDS {
            assert!(outlet(f.outlet).is_some(), "unknown outlet {}", f.outlet);
            assert!(
                f.url.starts_with("https://"),
                "feed url must be https: {}",
                f.url
            );
            assert!(urls.insert(f.url), "duplicate feed url: {}", f.url);
            seen_outlets.insert(f.outlet);
        }
        for o in OUTLETS {
            assert!(seen_outlets.contains(o.id), "outlet without feed: {}", o.id);
        }
    }

    #[test]
    fn topic_and_lean_serde_and_parse_round_trip() {
        for t in Topic::ALL {
            assert_eq!(Topic::parse(t.as_str()), Some(t));
            assert_eq!(
                serde_json::to_string(&t).unwrap(),
                format!("\"{}\"", t.as_str())
            );
        }
        assert_eq!(Topic::parse("cooking"), None);
        assert_eq!(serde_json::to_string(&Lean::Left).unwrap(), "\"left\"");
        assert_eq!(serde_json::to_string(&Lean::Centre).unwrap(), "\"centre\"");
        assert_eq!(serde_json::to_string(&Lean::Right).unwrap(), "\"right\"");
    }
}
