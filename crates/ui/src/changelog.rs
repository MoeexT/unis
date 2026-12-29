//! Structured Markdown rendering for the About page release notes and license notices.

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{self, metrics};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InlineStyle {
    Plain,
    Strong,
    Code,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InlineRun {
    pub(crate) text: String,
    pub(crate) style: InlineStyle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ChangelogBlock {
    Version {
        label: String,
        date: Option<String>,
    },
    Section {
        title: String,
    },
    Item {
        runs: Vec<InlineRun>,
    },
    Paragraph {
        runs: Vec<InlineRun>,
    },
    TableRow {
        cells: Vec<Vec<InlineRun>>,
        header: bool,
    },
}

/// Split inline Markdown into plain, strong, and code runs.
pub(crate) fn parse_inline(text: &str) -> Vec<InlineRun> {
    let mut runs = Vec::new();
    let mut plain_start = 0;
    let mut index = 0;
    while index < text.len() {
        let rest = &text[index..];
        if let Some(inner) = rest.strip_prefix("**")
            && let Some(end) = inner.find("**")
        {
            push_plain(&mut runs, &text[plain_start..index]);
            push_run(&mut runs, &inner[..end], InlineStyle::Strong);
            index += 2 + end + 2;
            plain_start = index;
            continue;
        }
        if let Some(inner) = rest.strip_prefix('`')
            && let Some(end) = inner.find('`')
        {
            push_plain(&mut runs, &text[plain_start..index]);
            push_run(&mut runs, &inner[..end], InlineStyle::Code);
            index += 1 + end + 1;
            plain_start = index;
            continue;
        }
        if rest.starts_with('[')
            && let Some(close) = rest.find("](")
            && let Some(end) = rest[close + 2..].find(')')
        {
            push_plain(&mut runs, &text[plain_start..index]);
            runs.extend(parse_inline(&rest[1..close]));
            index += close + 2 + end + 1;
            plain_start = index;
            continue;
        }
        let Some(character) = rest.chars().next() else {
            break;
        };
        index += character.len_utf8();
    }
    push_plain(&mut runs, &text[plain_start..]);
    runs
}

fn push_plain(runs: &mut Vec<InlineRun>, text: &str) {
    push_run(runs, text, InlineStyle::Plain);
}

fn push_run(runs: &mut Vec<InlineRun>, text: &str, style: InlineStyle) {
    if text.is_empty() {
        return;
    }
    runs.push(InlineRun {
        text: text.to_string(),
        style,
    });
}

/// Turn the Keep a Changelog Markdown into the blocks the About page renders.
pub(crate) fn parse_blocks(source: &str) -> Vec<ChangelogBlock> {
    let mut blocks = Vec::new();
    let mut paragraph: Vec<String> = Vec::new();
    let mut item: Option<String> = None;

    let flush_paragraph = |paragraph: &mut Vec<String>, blocks: &mut Vec<ChangelogBlock>| {
        if paragraph.is_empty() {
            return;
        }
        let text = paragraph.join(" ");
        paragraph.clear();
        let text = text.trim();
        if !text.is_empty() {
            blocks.push(ChangelogBlock::Paragraph {
                runs: parse_inline(text),
            });
        }
    };
    let flush_item = |item: &mut Option<String>, blocks: &mut Vec<ChangelogBlock>| {
        if let Some(text) = item.take() {
            let text = text.trim();
            if !text.is_empty() {
                blocks.push(ChangelogBlock::Item {
                    runs: parse_inline(text),
                });
            }
        }
    };

    for raw in source.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            flush_item(&mut item, &mut blocks);
            flush_paragraph(&mut paragraph, &mut blocks);
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("### ") {
            flush_item(&mut item, &mut blocks);
            flush_paragraph(&mut paragraph, &mut blocks);
            blocks.push(ChangelogBlock::Section {
                title: rest.trim().to_string(),
            });
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("## ") {
            flush_item(&mut item, &mut blocks);
            flush_paragraph(&mut paragraph, &mut blocks);
            blocks.push(parse_version_heading(rest));
            continue;
        }
        if trimmed.starts_with("# ") {
            flush_item(&mut item, &mut blocks);
            flush_paragraph(&mut paragraph, &mut blocks);
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("- ") {
            flush_item(&mut item, &mut blocks);
            flush_paragraph(&mut paragraph, &mut blocks);
            item = Some(rest.trim().to_string());
            continue;
        }
        if trimmed.starts_with('|') && trimmed.ends_with('|') && trimmed.len() >= 2 {
            flush_item(&mut item, &mut blocks);
            flush_paragraph(&mut paragraph, &mut blocks);
            let cells = trimmed[1..trimmed.len() - 1]
                .split('|')
                .map(str::trim)
                .collect::<Vec<_>>();
            let divider = cells.iter().all(|cell| {
                !cell.is_empty()
                    && cell
                        .chars()
                        .all(|character| matches!(character, '-' | ':' | ' '))
            });
            if !divider {
                let header = !matches!(blocks.last(), Some(ChangelogBlock::TableRow { .. }));
                blocks.push(ChangelogBlock::TableRow {
                    cells: cells.into_iter().map(parse_inline).collect(),
                    header,
                });
            }
            continue;
        }
        if let Some(current) = item.as_mut()
            && raw.starts_with(char::is_whitespace)
        {
            current.push(' ');
            current.push_str(trimmed);
            continue;
        }
        flush_item(&mut item, &mut blocks);
        paragraph.push(trimmed.to_string());
    }
    flush_item(&mut item, &mut blocks);
    flush_paragraph(&mut paragraph, &mut blocks);
    blocks
}

fn parse_version_heading(raw: &str) -> ChangelogBlock {
    let raw = raw.trim();
    let (label, date) = match raw.split_once(" - ") {
        Some((label, date)) => (label.trim(), Some(date.trim().to_string())),
        None => (raw, None),
    };
    let label = label
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim()
        .to_string();
    ChangelogBlock::Version { label, date }
}

/// Render the changelog as headings, grouped bullets, and inline emphasis.
pub(crate) fn render_markdown(source: &str, tokens: &theme::Tokens) -> AnyElement {
    let mut column = v_flex().w_full().gap(metrics::SPACE_1);
    let mut seen_version = false;
    for block in parse_blocks(source) {
        match block {
            ChangelogBlock::Version { label, date } => {
                let heading = h_flex()
                    .items_center()
                    .gap(metrics::SPACE_2)
                    .child(
                        div()
                            .text_size(metrics::FONT_MD)
                            .font_semibold()
                            .text_color(tokens.text)
                            .child(label),
                    )
                    .when_some(date, |this, date| {
                        this.child(
                            div()
                                .text_size(metrics::FONT_XS)
                                .text_color(tokens.text_muted)
                                .child(date),
                        )
                    });
                column = column.child(
                    div()
                        .w_full()
                        .when(seen_version, |this| {
                            this.mt(metrics::SPACE_4)
                                .pt(metrics::SPACE_4)
                                .border_t_1()
                                .border_color(tokens.border)
                        })
                        .when(!seen_version, |this| this.mt(metrics::SPACE_2))
                        .child(heading),
                );
                seen_version = true;
            }
            ChangelogBlock::Section { title } => {
                column = column.child(
                    div()
                        .mt(metrics::SPACE_1)
                        .text_size(metrics::FONT_XS)
                        .font_semibold()
                        .text_color(tokens.text_muted)
                        .child(title),
                );
            }
            ChangelogBlock::Item { runs } => {
                column = column.child(
                    h_flex()
                        .items_start()
                        .gap(metrics::SPACE_2)
                        .child(
                            div()
                                .flex_none()
                                .text_size(metrics::FONT_SM)
                                .text_color(tokens.text_muted)
                                .child("•"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(metrics::FONT_SM)
                                .text_color(tokens.text)
                                .child(styled_runs(runs, tokens)),
                        ),
                );
            }
            ChangelogBlock::Paragraph { runs } => {
                column = column.child(
                    div()
                        .text_size(metrics::FONT_SM)
                        .text_color(tokens.text_muted)
                        .child(styled_runs(runs, tokens)),
                );
            }
            ChangelogBlock::TableRow { cells, header } => {
                let mut runs = Vec::new();
                for (index, cell) in cells.into_iter().enumerate() {
                    if index > 0 {
                        runs.push(InlineRun {
                            text: " — ".to_string(),
                            style: InlineStyle::Plain,
                        });
                    }
                    runs.extend(cell);
                }
                column = column.child(
                    div()
                        .text_size(if header {
                            metrics::FONT_XS
                        } else {
                            metrics::FONT_SM
                        })
                        .when(header, |this| this.font_semibold())
                        .text_color(if header {
                            tokens.text_muted
                        } else {
                            tokens.text
                        })
                        .child(styled_runs(runs, tokens)),
                );
            }
        }
    }
    column.into_any_element()
}

fn styled_runs(runs: Vec<InlineRun>, tokens: &theme::Tokens) -> StyledText {
    let mut text = String::new();
    let mut highlights = Vec::new();
    for run in runs {
        let start = text.len();
        text.push_str(&run.text);
        let end = text.len();
        match run.style {
            InlineStyle::Plain => {}
            InlineStyle::Strong => highlights.push((
                start..end,
                HighlightStyle {
                    font_weight: Some(FontWeight::SEMIBOLD),
                    ..Default::default()
                },
            )),
            InlineStyle::Code => highlights.push((
                start..end,
                HighlightStyle {
                    color: Some(tokens.accent_text),
                    font_weight: Some(FontWeight::MEDIUM),
                    ..Default::default()
                },
            )),
        }
    }
    StyledText::new(text).with_highlights(highlights)
}

#[cfg(test)]
mod tests {
    use super::{ChangelogBlock, InlineRun, InlineStyle, parse_blocks, parse_inline};

    fn run(text: &str, style: InlineStyle) -> InlineRun {
        InlineRun {
            text: text.to_string(),
            style,
        }
    }

    #[test]
    fn inline_markers_become_styled_runs() {
        assert_eq!(
            parse_inline("Keeps **bold** and `code` text"),
            vec![
                run("Keeps ", InlineStyle::Plain),
                run("bold", InlineStyle::Strong),
                run(" and ", InlineStyle::Plain),
                run("code", InlineStyle::Code),
                run(" text", InlineStyle::Plain),
            ]
        );
    }

    #[test]
    fn markdown_links_keep_their_label() {
        assert_eq!(
            parse_inline("Follows [Keep a Changelog](https://example.test)."),
            vec![
                run("Follows ", InlineStyle::Plain),
                run("Keep a Changelog", InlineStyle::Plain),
                run(".", InlineStyle::Plain),
            ]
        );
    }

    #[test]
    fn unmatched_markers_stay_literal() {
        assert_eq!(
            parse_inline("2 ** 3 and `open"),
            vec![run("2 ** 3 and `open", InlineStyle::Plain)]
        );
    }

    #[test]
    fn changelog_groups_versions_sections_and_continuations() {
        let blocks = parse_blocks(
            "# Changelog\n\nIntro `note`.\n\n## [Unreleased]\n\n### Added\n\n- First item that\n  wraps on the next line\n- **Second** item\n\n## [0.2.0] - 2026-12-29\n\nFirst release.\n",
        );
        assert_eq!(
            blocks,
            vec![
                ChangelogBlock::Paragraph {
                    runs: vec![
                        run("Intro ", InlineStyle::Plain),
                        run("note", InlineStyle::Code),
                        run(".", InlineStyle::Plain),
                    ],
                },
                ChangelogBlock::Version {
                    label: "Unreleased".to_string(),
                    date: None,
                },
                ChangelogBlock::Section {
                    title: "Added".to_string(),
                },
                ChangelogBlock::Item {
                    runs: vec![run(
                        "First item that wraps on the next line",
                        InlineStyle::Plain,
                    )],
                },
                ChangelogBlock::Item {
                    runs: vec![
                        run("Second", InlineStyle::Strong),
                        run(" item", InlineStyle::Plain),
                    ],
                },
                ChangelogBlock::Version {
                    label: "0.2.0".to_string(),
                    date: Some("2026-12-29".to_string()),
                },
                ChangelogBlock::Paragraph {
                    runs: vec![run("First release.", InlineStyle::Plain)],
                },
            ]
        );
    }

    #[test]
    fn markdown_table_rows_keep_their_cells() {
        let blocks = parse_blocks(
            "| Crate | License | Purpose |\n| --- | --- | --- |\n| `gpui` | Apache-2.0 | UI framework |\n",
        );
        assert_eq!(
            blocks,
            vec![
                ChangelogBlock::TableRow {
                    cells: vec![
                        vec![run("Crate", InlineStyle::Plain)],
                        vec![run("License", InlineStyle::Plain)],
                        vec![run("Purpose", InlineStyle::Plain)],
                    ],
                    header: true,
                },
                ChangelogBlock::TableRow {
                    cells: vec![
                        vec![run("gpui", InlineStyle::Code)],
                        vec![run("Apache-2.0", InlineStyle::Plain)],
                        vec![run("UI framework", InlineStyle::Plain)],
                    ],
                    header: false,
                },
            ]
        );
    }
}
