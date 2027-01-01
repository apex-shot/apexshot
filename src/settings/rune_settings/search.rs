//! Finding a setting by name, the Ctrl+K palette.

use super::pages::{sections, Control, Desktop};
use super::Page;
use crate::config::AppConfig;

/// The most results listed at once.
const LIMIT: usize = 8;

pub(super) struct Hit {
    pub page: Page,
    /// The row to point at, or None for the page itself.
    pub row: Option<&'static str>,
    pub title: String,
    /// Where it lives: the page, and the section within it.
    pub place: String,
}

/// What `query` matches. Pages by name come first, then settings by their
/// title, then by their explanation, section or choices. An empty query lists
/// the pages.
pub(super) fn results(query: &str, config: &AppConfig, desktop: &Desktop) -> Vec<Hit> {
    let wanted = query.trim().to_lowercase();
    let page_hit = |page: Page| Hit {
        page,
        row: None,
        title: page.title(),
        place: String::new(),
    };
    if wanted.is_empty() {
        return Page::ALL.into_iter().map(page_hit).collect();
    }
    let holds = |text: &str| text.to_lowercase().contains(&wanted);

    let mut pages = Vec::new();
    let mut titled = Vec::new();
    let mut mentioned = Vec::new();
    for page in Page::ALL {
        if holds(&page.title()) {
            pages.push(page_hit(page));
        }
        for section in sections(page, config, desktop) {
            for row in &section.rows {
                let hit = Hit {
                    page,
                    row: Some(row.id),
                    title: row.title.clone(),
                    place: format!("{} › {}", page.title(), section.title),
                };
                let choice = match &row.control {
                    Control::Select(choices)
                    | Control::Segments(choices)
                    | Control::Radios(choices)
                    | Control::Themes(choices) => {
                        choices.options.iter().any(|option| holds(&option.label))
                    }
                    _ => false,
                };
                if holds(&row.title) {
                    titled.push(hit);
                } else if choice || holds(&section.title) || row.hint.as_deref().is_some_and(holds)
                {
                    mentioned.push(hit);
                }
            }
        }
    }
    pages
        .into_iter()
        .chain(titled)
        .chain(mentioned)
        .take(LIMIT)
        .collect()
}
