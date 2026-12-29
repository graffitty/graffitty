//! Render owned notices in the language of the window displaying them.
#[derive(Clone, Debug, PartialEq)]
pub enum NoticeBody {
    Literal(String),
    Template(&'static str, Vec<Self>),
    WithDetail(&'static str, String),
}

fn bounded(value: &str) -> String {
    value.chars().take(16384).collect()
}

impl From<&str> for NoticeBody {
    fn from(value: &str) -> Self {
        Self::Literal(bounded(value))
    }
}

impl From<String> for NoticeBody {
    fn from(value: String) -> Self {
        value.as_str().into()
    }
}

impl NoticeBody {
    pub fn key(source: &'static str) -> Self {
        Self::Template(source, Vec::new())
    }

    pub fn render(&self, label: impl Fn(&str) -> String) -> String {
        self.format(&label)
    }

    fn format(&self, label: &dyn Fn(&str) -> String) -> String {
        match self {
            Self::Literal(value) => value.clone(),
            Self::WithDetail(key, detail) => bounded(&format!("{}\n{detail}", label(key))),
            Self::Template(key, args) => {
                let source = label(key);
                let mut rest = source.as_str();
                let mut text = String::new();
                // Only scan the template. A page title can itself contain "%s".
                for arg in args {
                    let Some(at) = rest.match_indices('%').find_map(|(at, _)| {
                        matches!(rest.as_bytes().get(at + 1), Some(b's' | b'd')).then_some(at)
                    }) else {
                        break;
                    };
                    text.push_str(&rest[..at]);
                    text.push_str(&arg.format(label));
                    rest = &rest[at + 2..];
                }
                text.push_str(rest);
                bounded(&text)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::NoticeBody;

    #[test]
    fn render_again_translates_only_the_template_and_catalog_arguments() {
        let body = NoticeBody::Template(
            "%s stopped unexpectedly: %s",
            vec!["예 %s %d".into(), "denied".into()],
        );
        assert_eq!(
            body.render(str::to_owned),
            "예 %s %d stopped unexpectedly: denied"
        );
        assert_eq!(body.render(|_| "%s / %s".into()), "예 %s %d / denied");
        let fallback = NoticeBody::Template(
            "%s crashed. Reload the page to continue.",
            vec![NoticeBody::key("Chromium")],
        );
        assert!(
            fallback
                .render(|s| super::super::text("ko", s).into_owned())
                .contains("브라우저")
        );
    }
}
