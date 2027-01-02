//! One entry per file type: which endings it opens, how it is shown, and what
//! can be done with it. A new type is one new entry. Mirrored in
//! `src/features/files/kinds.ts`.

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum View {
    Markdown,
    Latex,
    Text,
    Pdf,
    Office,
    Image,
}

#[derive(Debug)]
pub struct Kind {
    pub view: View,
    pub endings: &'static [&'static str],
    /// A new empty or typed file of this type can be made.
    pub create: bool,
    /// The text can be changed.
    pub edit: bool,
}

pub const KINDS: &[Kind] = &[
    Kind {
        view: View::Markdown,
        endings: &["md", "markdown"],
        create: true,
        edit: true,
    },
    Kind {
        view: View::Latex,
        endings: &["tex", "bib", "sty", "cls"],
        create: true,
        edit: true,
    },
    Kind {
        view: View::Text,
        endings: &["txt", "csv", "json", "yaml", "yml", "toml", "xml"],
        create: true,
        edit: true,
    },
    Kind {
        view: View::Pdf,
        endings: &["pdf"],
        create: false,
        edit: false,
    },
    // Made by container jobs; looked at here, edited elsewhere.
    Kind {
        view: View::Office,
        endings: &["docx", "pptx"],
        create: false,
        edit: false,
    },
    Kind {
        view: View::Image,
        endings: &["png", "jpg", "jpeg", "svg"],
        create: false,
        edit: false,
    },
];

/// The type a file name opens as; `None` for anything the Files screen can't show.
pub fn of(name: &str) -> Option<&'static Kind> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    KINDS.iter().find(|k| k.endings.contains(&ext.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_is_chosen_by_ending() {
        assert_eq!(of("a.MD").map(|k| k.view), Some(View::Markdown));
        assert_eq!(of("paper.tex").map(|k| k.view), Some(View::Latex));
        assert_eq!(of("x.pdf").map(|k| k.edit), Some(false));
        assert!(of("photo.webp").is_none());
        assert!(of("Makefile").is_none());
    }
}
