//! The Antigravity CLI (agy) screen, matched to recordings of agy 1.6.5.
//! Unlike Codex and Claude Code, its composer follows the transcript down the
//! screen until the terminal is full.
use super::{Entry, Playback, Provider, Scenario, Step, palette::Palette, presentation};
use crate::prompt_editor::{self, PromptEditor};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};
use ratatui_textarea::TextArea;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Column, character, foreground and background of every cell of the logo.
type Cell = (u16, char, u32, Option<u32>);
const LOGO: [&[Cell]; 5] = [
    &[
        (6, '▄', 0xdbb131, None),
        (7, '▀', 0xf2922e, Some(0xf6912e)),
        (8, '▀', 0xf07236, Some(0xf37337)),
        (9, '▄', 0xf0583b, None),
    ],
    &[
        (5, '▀', 0x9ec345, Some(0x86c64e)),
        (6, '▀', 0xb5b43e, Some(0x75b45e)),
        (7, '▀', 0xe2993d, Some(0xcc954d)),
        (8, '▀', 0xf67a34, Some(0xef7947)),
        (9, '▀', 0xf86a35, Some(0xe16652)),
        (10, '▀', 0xef5442, Some(0xe14f59)),
    ],
    &[
        (4, '▀', 0x7cc251, Some(0x80c654)),
        (5, '▀', 0x71c25c, Some(0x54b881)),
        (6, '▀', 0x5ca98f, Some(0x4097de)),
        (7, '▀', 0x5c91b3, None),
        (8, '▀', 0x8373b0, None),
        (9, '▀', 0x746fc3, Some(0x4a7ee4)),
        (10, '▀', 0x995da8, Some(0x706ece)),
        (11, '▀', 0x9c5b97, Some(0x8f64b4)),
    ],
    &[
        (3, '▄', 0x6dc694, None),
        (4, '▀', 0x61c37d, Some(0x62bad5)),
        (5, '▀', 0x43aeab, Some(0x47a8dc)),
        (10, '▀', 0x4a80ea, Some(0x3d89fb)),
        (11, '▀', 0x6c73d8, Some(0x4a81f0)),
        (12, '▄', 0x6579e1, None),
    ],
    &[
        (2, '▄', 0x67b9f4, None),
        (3, '▀', 0x6bc7a3, Some(0x64b6f6)),
        (4, '▀', 0x64b6f6, None),
        (11, '▀', 0x3886fb, None),
        (12, '▀', 0x4881f4, Some(0x3883f9)),
        (13, '▄', 0x3d85fc, None),
    ],
];
/// Where the text beside the logo starts.
const HEADER_COLUMN: usize = 18;
const PLACEHOLDER: &str = "Auto mode: edits & safe commands auto-approved (shift+tab to cycle)";
const SPINNER: [&str; 8] = ["⣷", "⣯", "⣟", "⡿", "⢿", "⣻", "⣽", "⣾"];
/// The rule above each question is never wider than this.
const QUESTION_RULE: usize = 60;
/// A turn runs this long before its tip appears.
const TIP_MS: u64 = 6000;

fn gray() -> Style {
    Style::default().fg(Color::DarkGray)
}
fn white() -> Style {
    Style::default().fg(Color::Gray)
}
fn blue() -> Style {
    Style::default().fg(Color::LightBlue)
}
fn bold(color: Color) -> Style {
    Style::default().fg(color).add_modifier(Modifier::BOLD)
}
fn rgb(hex: u32) -> Color {
    Color::Rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

fn header(settings: &Scenario, width: u16) -> Vec<Line<'static>> {
    let clean = |text: &str| super::scenario::clean(text).replace(['\n', '\t'], " ");
    let account = clean(
        settings
            .billing
            .as_deref()
            .unwrap_or(Provider::Agy.billing()),
    );
    let beside = [
        Span::styled(
            format!("Antigravity CLI {}", clean(&settings.version)),
            bold(Color::LightBlue),
        ),
        Span::styled(account, gray()),
        Span::styled(clean(&settings.model), gray()),
        Span::styled(clean(&settings.directory), gray()),
        Span::raw(""),
    ];
    // A narrow terminal has the text below the logo, cut at the edge.
    let fits = beside
        .iter()
        .all(|text| HEADER_COLUMN + text.width() <= usize::from(width));
    let mut lines = vec![Line::default()];
    for (cells, text) in LOGO.iter().zip(&beside) {
        let mut spans = Vec::new();
        let mut column = 0;
        for &(x, glyph, fg, bg) in *cells {
            spans.push(Span::raw(" ".repeat(usize::from(x) - column)));
            let mut style = Style::default().fg(rgb(fg));
            if let Some(bg) = bg {
                style = style.bg(rgb(bg));
            }
            spans.push(Span::styled(glyph.to_string(), style));
            column = usize::from(x) + 1;
        }
        if fits && !text.content.is_empty() {
            spans.push(Span::raw(" ".repeat(HEADER_COLUMN - column)));
            spans.push(text.clone());
        }
        lines.push(presentation::clip(Line::from(spans), width));
    }
    if !fits {
        lines.push(Line::default());
        for text in beside.into_iter().filter(|text| !text.content.is_empty()) {
            let style = text.style;
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(text.content.into_owned(), style),
            ]));
        }
    }
    lines.push(Line::default());
    lines
}

/// Inline Markdown: bold, code and links.
fn inline(text: &str) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut rest = text;
    let mut plain = String::new();
    while let Some(first) = rest.chars().next() {
        let found = if let Some(tail) = rest.strip_prefix("**") {
            tail.find("**").map(|end| {
                let style = Style::default().add_modifier(Modifier::BOLD);
                (
                    Span::styled(tail[..end].to_owned(), style),
                    &tail[end + 2..],
                )
            })
        } else if let Some(tail) = rest.strip_prefix('`') {
            tail.find('`').map(|end| {
                (
                    Span::styled(tail[..end].to_owned(), blue()),
                    &tail[end + 1..],
                )
            })
        } else if let Some(tail) = rest.strip_prefix('[') {
            tail.split_once("](")
                .filter(|(label, _)| !label.contains([']', '[']))
                .and_then(|(label, tail)| {
                    let style = Style::default()
                        .fg(Color::Blue)
                        .add_modifier(Modifier::UNDERLINED);
                    Some((
                        Span::styled(label.to_owned(), style),
                        tail.split_once(')')?.1,
                    ))
                })
        } else {
            None
        };
        if let Some((span, tail)) = found {
            if !plain.is_empty() {
                spans.push(Span::raw(std::mem::take(&mut plain)));
            }
            spans.push(span);
            rest = tail;
        } else {
            plain.push(first);
            rest = &rest[first.len_utf8()..];
        }
    }
    if !plain.is_empty() {
        spans.push(Span::raw(plain));
    }
    spans
}

/// Wrap styled text at spaces. Continuation rows start below the text.
fn wrap(first: Span<'static>, spans: Vec<Span<'static>>, width: usize) -> Vec<Line<'static>> {
    let indent = first.width();
    let room = width.saturating_sub(indent).max(1);
    let mut rows = vec![vec![first]];
    let mut used = 0;
    // Words keep their own styles; a word may cross several spans.
    let mut word: Vec<Span<'static>> = Vec::new();
    let mut word_width = 0;
    let mut gap: Option<Span<'static>> = None;
    let flush = |rows: &mut Vec<Vec<Span<'static>>>,
                 used: &mut usize,
                 word: &mut Vec<Span<'static>>,
                 word_width: &mut usize,
                 gap: &mut Option<Span<'static>>| {
        if word.is_empty() {
            return;
        }
        let space = gap.as_ref().map_or(0, Span::width);
        if *used > 0 && *used + space + *word_width > room {
            rows.push(vec![Span::raw(" ".repeat(indent))]);
            *used = 0;
            *gap = None;
        }
        if let Some(space) = gap.take() {
            *used += space.width();
            rows.last_mut().expect("a row").push(space);
        }
        for span in word.drain(..) {
            for glyph in span.content.graphemes(true) {
                if *used + glyph.width() > room && *used > 0 {
                    rows.push(vec![Span::raw(" ".repeat(indent))]);
                    *used = 0;
                }
                *used += glyph.width();
                let row = rows.last_mut().expect("a row");
                match row.last_mut() {
                    Some(last) if row_joins(last, span.style) => {
                        last.content.to_mut().push_str(glyph)
                    }
                    _ => row.push(Span::styled(glyph.to_owned(), span.style)),
                }
            }
        }
        *word_width = 0;
    };
    for span in spans {
        for piece in span.content.split_inclusive(' ') {
            let text = piece.trim_end_matches(' ');
            if !text.is_empty() {
                word_width += text.width();
                word.push(Span::styled(text.to_owned(), span.style));
            }
            if piece.ends_with(' ') {
                flush(&mut rows, &mut used, &mut word, &mut word_width, &mut gap);
                match &mut gap {
                    Some(space) => space.content.to_mut().push(' '),
                    None => gap = Some(Span::styled(" ", span.style)),
                }
            }
        }
    }
    flush(&mut rows, &mut used, &mut word, &mut word_width, &mut gap);
    rows.into_iter().map(Line::from).collect()
}
fn row_joins(last: &Span<'_>, style: Style) -> bool {
    last.style == style && !last.content.trim().is_empty()
}

fn message(text: &str, palette: Palette, width: usize) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut code: Option<(String, String)> = None;
    let show = |language: &str, source: &str| {
        presentation::code(source, language, Provider::Claude, palette)
            .into_iter()
            .map(|mut line| {
                line.spans.insert(0, Span::raw("    "));
                line
            })
            .collect::<Vec<_>>()
    };
    for row in text.lines() {
        if let Some(language) = row.trim_start().strip_prefix("```") {
            code = match code.take() {
                Some((language, source)) => {
                    lines.extend(show(&language, &source));
                    None
                }
                None => Some((language.trim().to_owned(), String::new())),
            };
        } else if let Some((_, source)) = &mut code {
            source.push_str(row);
            source.push('\n');
        } else if let Some(title) = row.strip_prefix('#') {
            let title = title.trim_start_matches('#').trim();
            let style = Style::default().add_modifier(Modifier::BOLD);
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(format!(" {title} "), style),
            ]));
        } else if let Some(item) = row.strip_prefix("- ").or_else(|| row.strip_prefix("* ")) {
            lines.extend(wrap(Span::raw("  • "), inline(item), width));
        } else if row.trim().is_empty() {
            lines.push(Line::default());
        } else {
            lines.extend(wrap(Span::raw("  "), inline(row), width));
        }
    }
    if let Some((language, source)) = code {
        lines.extend(show(&language, &source));
    }
    lines
}

fn shell(name: &str) -> bool {
    ["bash", "shell", "exec_command", "run_command"]
        .iter()
        .any(|n| name.eq_ignore_ascii_case(n))
}
fn reads(name: &str) -> bool {
    ["read", "read_file", "view_file"]
        .iter()
        .any(|n| name.eq_ignore_ascii_case(n))
}
fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// A finished or running tool in one row, and its details when expanded.
fn tool(
    entry: &Entry,
    palette: Palette,
    width: u16,
    newest: bool,
    expanded: bool,
) -> Vec<Line<'static>> {
    let (verb, count, subject, complete, failed) = match entry {
        Entry::Tool {
            name,
            input,
            complete,
            exit_code,
            ..
        } => {
            let input = input.lines().next().unwrap_or("").to_owned();
            let failed = *complete && *exit_code != 0;
            if shell(name) {
                (
                    if *complete { "Ran" } else { "Running" }.to_owned(),
                    "",
                    input,
                    *complete,
                    failed,
                )
            } else if reads(name) {
                let verb = if *complete { "Explored" } else { "Exploring" };
                (
                    verb.to_owned(),
                    " 1 file",
                    file_name(&input).to_owned(),
                    *complete,
                    failed,
                )
            } else {
                (name.clone(), "", input, *complete, failed)
            }
        }
        Entry::Edit { path, complete, .. } => {
            let verb = if *complete { "Edited" } else { "Editing" };
            (
                verb.to_owned(),
                " 1 file",
                file_name(path).to_owned(),
                *complete,
                false,
            )
        }
        _ => return Vec::new(),
    };
    let dot = match (complete, failed) {
        (false, _) => Color::Yellow,
        (true, false) => Color::Green,
        (true, true) => Color::Red,
    };
    let hint = match (newest, expanded) {
        (false, _) => "",
        (true, false) => " (ctrl+o to expand)",
        (true, true) => " (ctrl+o to collapse)",
    };
    let end = if failed { " failed" } else { "" };
    // A long command gives way, so the hint stays visible.
    let taken = verb.width() + count.len() + end.len() + hint.len() + 5;
    let subject = presentation::clip(
        Line::from(super::scenario::clean(&subject)),
        width.saturating_sub(taken as u16).max(8),
    );
    let mut lines = vec![presentation::clip(
        Line::from(vec![
            Span::styled("●", Style::default().fg(dot)),
            Span::raw(" "),
            Span::styled(verb, bold(Color::Yellow)),
            Span::raw(format!("{count} ")),
            Span::styled(format!("({subject}){end}{hint}"), white()),
        ]),
        width,
    )];
    if !expanded || !newest {
        return lines;
    }
    let bar = |line: Line<'static>| {
        let mut spans = vec![Span::styled("│ ", white())];
        spans.extend(line.spans);
        presentation::clip(Line::from(spans).style(line.style), width)
    };
    match entry {
        Entry::Tool {
            name,
            input,
            output,
            exit_code,
            ..
        } => {
            lines.push(bar(Line::from(vec![
                Span::styled("●", Style::default().fg(dot)),
                Span::raw(" "),
                Span::styled(name.clone(), bold(Color::Yellow)),
                Span::styled(format!("({})", input.replace('\n', " ")), white()),
            ])));
            let mut rows = Vec::new();
            if failed {
                rows.extend([
                    format!("Command exited with code {exit_code}."),
                    String::new(),
                    "Command output:".into(),
                ]);
            }
            rows.extend(output.lines().map(str::to_owned));
            for (i, row) in rows.into_iter().enumerate() {
                let lead = if i == 0 { "  ⎿  " } else { "     " };
                lines.push(bar(Line::from(vec![
                    Span::styled(lead, white()),
                    Span::raw(row),
                ])));
            }
        }
        Entry::Edit { .. } if complete => lines.extend(
            presentation::edit(
                entry,
                Provider::Claude,
                palette,
                width.saturating_sub(2),
                true,
            )
            .into_iter()
            .filter(|line| !line.to_string().contains("− Show less"))
            .map(bar),
        ),
        _ => (),
    }
    lines
}

fn blank(lines: &mut Vec<Line<'static>>) {
    if lines.last().is_some_and(|line| line.width() > 0) {
        lines.push(Line::default());
    }
}

fn history(
    playback: &Playback,
    settings: &Scenario,
    palette: Palette,
    width: u16,
    expanded: bool,
) -> Vec<Line<'static>> {
    let mut lines = header(settings, width);
    let room = usize::from(width.saturating_sub(2).max(1));
    let is_tool = |entry: &Entry| matches!(entry, Entry::Tool { .. } | Entry::Edit { .. });
    let newest = playback.history.iter().rposition(is_tool);
    for (i, entry) in playback.history.iter().enumerate() {
        match entry {
            Entry::User(text) => {
                blank(&mut lines);
                lines.push(Line::styled(
                    "─".repeat(QUESTION_RULE.min(width.into())),
                    gray(),
                ));
                let mut mark = "> ";
                for row in text.split('\n') {
                    let text = vec![Span::styled(row.to_owned(), bold(Color::Blue))];
                    lines.extend(wrap(Span::styled(mark, bold(Color::Blue)), text, room));
                    mark = "  ";
                }
            }
            Entry::Message(text) => {
                blank(&mut lines);
                // Recorded answers wrap one column before questions do.
                lines.extend(message(text, palette, room.saturating_sub(1)));
            }
            Entry::Tool { .. } | Entry::Edit { .. } => {
                if i.checked_sub(1)
                    .is_none_or(|before| !is_tool(&playback.history[before]))
                {
                    blank(&mut lines);
                }
                lines.extend(tool(entry, palette, width, newest == Some(i), expanded));
            }
            Entry::Note(text) => {
                blank(&mut lines);
                lines.push(Line::styled(
                    format!("  ⎿  {text} · What should Antigravity CLI do instead?"),
                    gray(),
                ));
            }
            // agy prints no line when a turn ends.
            Entry::Completed(_) => blank(&mut lines),
        }
    }
    lines
}

/// What the spinner says: the script's own words, or the kind of the last tool.
fn activity(playback: &Playback) -> String {
    if let Some(active) = &playback.active
        && let Some(Step::Think { text, .. }) = active.steps.get(active.index)
        && !text.is_empty()
    {
        return format!("{text}...");
    }
    let turn = playback
        .history
        .iter()
        .rev()
        .take_while(|entry| !matches!(entry, Entry::User(_)));
    for entry in turn {
        match entry {
            Entry::Tool { name, .. } if shell(name) => return "Running command...".into(),
            Entry::Tool { name, .. } if reads(name) => return "Reading file...".into(),
            Entry::Edit { .. } => return "Editing files...".into(),
            Entry::Tool { .. } => return "Working...".into(),
            _ => (),
        }
    }
    "Generating...".into()
}

/// A five-cell highlight crosses the text at 75 ms a cell, then rests.
fn spinner(text: &str, elapsed: u64) -> Line<'static> {
    let glyphs: Vec<&str> = text.graphemes(true).collect();
    let period = (glyphs.len() as u64 + 5) * 75 + 550;
    let front = ((elapsed % period) as i64 - 340 + 37).div_euclid(75);
    let mut spans = vec![Span::raw(format!(
        "{} ",
        SPINNER[(elapsed / 100 % 8) as usize]
    ))];
    for (i, glyph) in glyphs.into_iter().enumerate() {
        let lit = (front - 5..front).contains(&(i as i64));
        spans.push(Span::styled(
            glyph.to_owned(),
            if lit { blue() } else { gray() },
        ));
    }
    Line::from(spans)
}

/// The hint of an empty composer, cut with three dots one column before the edge.
fn placeholder(width: usize) -> String {
    if PLACEHOLDER.len() < width {
        return PLACEHOLDER.into();
    }
    format!("{}...", &PLACEHOLDER[..width.saturating_sub(4)])
}

/// "Gemini Neon (XHigh)" is "Gemini Neon · xhigh" in the footer.
fn footer(model: &str, active: bool, width: u16) -> Line<'static> {
    let model = super::scenario::clean(model);
    let model = match model.strip_suffix(')').and_then(|m| m.rsplit_once(" (")) {
        Some((name, effort)) => format!("{name} · {}", effort.to_lowercase()),
        None => model,
    };
    let left = if active {
        "esc to cancel"
    } else {
        "? for shortcuts"
    };
    let right = format!(" · {model}");
    let gap = usize::from(width).saturating_sub(left.width() + 4 + right.width());
    let mut spans = vec![Span::styled(left, gray())];
    if gap > 0 {
        spans.extend([
            Span::raw(" ".repeat(gap)),
            Span::styled("auto", Style::default().fg(Color::Yellow)),
            Span::styled(right, super::palette::faint()),
        ]);
    }
    presentation::clip(Line::from(spans), width)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render(
    frame: &mut Frame,
    playback: &Playback,
    settings: &Scenario,
    elapsed: u64,
    queued: usize,
    draft: &mut TextArea<'static>,
    editor: &mut PromptEditor,
    scroll: u16,
    palette: Palette,
    expanded: bool,
) {
    let area = frame.area();
    let active = playback.active.is_some();
    let mut lines = history(playback, settings, palette, area.width, expanded);
    if active {
        lines.push(presentation::clip(
            spinner(&activity(playback), elapsed),
            area.width,
        ));
        let tip = settings.tip.as_deref().unwrap_or(Provider::Agy.tip());
        if elapsed >= TIP_MS && !tip.is_empty() {
            let tip = Line::styled(format!("└ Tip: {}", super::scenario::clean(tip)), gray());
            lines.push(presentation::clip(tip, area.width));
        }
    }
    if queued > 0 {
        let plural = if queued == 1 { "" } else { "s" };
        lines.push(Line::styled(
            format!("  {queued} message{plural} queued"),
            gray(),
        ));
    }
    let input = prompt_editor::rows(draft, area.width - 2, 6).min(area.height - 3);
    let room = area.height.saturating_sub(input + 3);
    let shown = (lines.len().min(room.into())) as u16;
    let hidden = lines.len() - usize::from(shown);
    let start = hidden.saturating_sub(scroll.into());
    let visible: Vec<_> = lines.into_iter().skip(start).take(shown.into()).collect();
    frame.render_widget(
        Paragraph::new(visible),
        Rect::new(area.x, area.y, area.width, shown),
    );
    let mut y = area.y + shown;
    let rule = || Paragraph::new("─".repeat(area.width.into())).style(gray());
    frame.render_widget(rule(), Rect::new(area.x, y, area.width, 1));
    y += 1;
    frame.render_widget(
        Paragraph::new(Span::styled(">", blue())),
        Rect::new(area.x, y, 2, 1),
    );
    let field = Rect::new(area.x + 2, y, area.width - 2, input);
    draft.set_style(Style::default());
    draft.set_cursor_line_style(Style::default());
    draft.set_cursor_style(Style::default().add_modifier(Modifier::REVERSED));
    draft.set_placeholder_text("");
    editor.render(frame, draft, field);
    if draft.is_empty() {
        if playback.history.is_empty() {
            frame.render_widget(
                Paragraph::new(Line::styled(placeholder(field.width.into()), gray())),
                field,
            );
        }
        frame.set_cursor_position((field.x, field.y));
    }
    y += input;
    frame.render_widget(rule(), Rect::new(area.x, y, area.width, 1));
    frame.render_widget(
        Paragraph::new(footer(&settings.model, active, area.width)),
        Rect::new(area.x, y + 1, area.width, 1),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};
    use serde_json::json;

    fn settings(turns: serde_json::Value) -> Scenario {
        let mut settings: Scenario = serde_json::from_value(
            json!({"char_ms": 0, "directory": "/home/demo", "turns": turns}),
        )
        .unwrap();
        settings.model = Provider::Agy.model().into();
        settings.version = Provider::Agy.version().into();
        settings
    }
    fn draw(
        playback: &Playback,
        settings: &Scenario,
        size: (u16, u16),
        elapsed: u64,
        expanded: bool,
    ) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(size.0, size.1)).unwrap();
        terminal
            .draw(|frame| {
                render(
                    frame,
                    playback,
                    settings,
                    elapsed,
                    0,
                    &mut TextArea::default(),
                    &mut PromptEditor::default(),
                    0,
                    Palette::default(),
                    expanded,
                )
            })
            .unwrap();
        terminal.backend().buffer().clone()
    }
    fn rows(buffer: &Buffer) -> Vec<String> {
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect()
    }
    const COMMAND: &str = r#"python3 -c "from calc import add; print(add(2, 3))""#;
    fn fix() -> Scenario {
        settings(json!([{"steps": [
            {"type": "think", "ms": 1000},
            {"type": "tool", "name": "Read", "input": "calc.py", "ms": 100},
            {"type": "edit", "path": "src/calc.py", "before": "a - b\n", "after": "a + b\n", "ms": 100},
            {"type": "tool", "name": "Bash", "input": COMMAND, "output": "5", "ms": 100},
            {"type": "message", "text": "I fixed `add` in [calc.py:1-2](file:///calc.py) to return `a + b` instead of `a - b`, and running `add(2, 3)` now prints `5`.", "char_ms": 0}
        ]}]))
    }

    /// The same question, tools and answer as the recording, at its size.
    #[test]
    fn a_turn_matches_the_recorded_screens() {
        let settings = fix();
        let mut playback = Playback::new("Antigravity CLI".into());
        let size = (100, 40);
        let rule = "─".repeat(100);
        let home = rows(&draw(&playback, &settings, size, 0, false));
        assert_eq!(home[1], "      ▄▀▀▄        Antigravity CLI 1.6.5");
        assert_eq!(home[2], "     ▀▀▀▀▀▀       Google AI Ultra");
        assert_eq!(home[3], "    ▀▀▀▀▀▀▀▀      Gemini Neon (XHigh)");
        assert_eq!(home[5], "  ▄▀▀      ▀▀▄");
        assert_eq!(
            (home[7].as_str(), home[9].as_str()),
            (rule.as_str(), rule.as_str())
        );
        assert_eq!(home[8], format!("> {PLACEHOLDER}"));
        assert_eq!(
            home[10],
            format!(
                "? for shortcuts{}auto · Gemini Neon · xhigh",
                " ".repeat(59)
            )
        );

        playback.start(
            &format!("Read calc.py, fix the bug in add, then run {COMMAND} and tell me the result in one sentence."),
            &settings,
        );
        let busy = rows(&draw(&playback, &settings, size, 0, false));
        assert_eq!(busy[7], "─".repeat(60));
        assert_eq!(
            busy[8],
            format!("> Read calc.py, fix the bug in add, then run {COMMAND}")
        );
        assert_eq!(busy[9], "  and tell me the result in one sentence.");
        assert_eq!(busy[10], "⣷ Generating...");
        assert_eq!((busy[11].as_str(), busy[12].as_str()), (rule.as_str(), ">"));
        assert!(busy[14].starts_with("esc to cancel "));

        playback.advance(1000);
        let reading = rows(&draw(&playback, &settings, size, 1000, false));
        assert_eq!(
            reading[11],
            "● Exploring 1 file (calc.py) (ctrl+o to expand)"
        );
        playback.advance(1250);
        let running = rows(&draw(&playback, &settings, size, 7250, false));
        assert_eq!(running[11], "● Explored 1 file (calc.py)");
        assert_eq!(running[12], "● Edited 1 file (calc.py)");
        assert_eq!(
            running[13],
            format!("● Running ({COMMAND}) (ctrl+o to expand)")
        );
        assert!(running[14].ends_with(" Running command..."));
        assert_eq!(
            running[15],
            "└ Tip: Use /btw to ask a question without breaking context."
        );

        playback.advance(1300);
        let buffer = draw(&playback, &settings, size, 0, false);
        let done = rows(&buffer);
        assert_eq!(done[13], format!("● Ran ({COMMAND}) (ctrl+o to expand)"));
        assert_eq!(done[14], "");
        assert_eq!(
            done[15],
            "  I fixed add in calc.py:1-2 to return a + b instead of a - b, and running add(2, 3) now prints"
        );
        assert_eq!(done[16], "  5.");
        assert_eq!(
            (done[17].as_str(), done[18].as_str(), done[19].as_str()),
            ("", rule.as_str(), ">")
        );
        // Colors of the recorded cells: dot, verb, file, code and link.
        let fg = |x, y| buffer[(x, y)].fg;
        assert_eq!(
            (fg(0, 11), fg(2, 11), fg(18, 11)),
            (Color::Green, Color::Yellow, Color::Gray)
        );
        assert_eq!(
            (fg(10, 15), fg(17, 15), fg(2, 16)),
            (Color::LightBlue, Color::Blue, Color::LightBlue)
        );
        assert_eq!(
            (fg(0, 8), fg(6, 1)),
            (Color::Blue, Color::Rgb(0xdb, 0xb1, 0x31))
        );
    }

    /// (milliseconds after the label appeared, gray cells, then lit cells), as recorded.
    #[test]
    fn the_highlight_and_spinner_follow_the_recording() {
        let lit = |ms| {
            let line = spinner("Generating...", ms);
            line.spans[1..]
                .iter()
                .enumerate()
                .filter(|(_, s)| s.style == blue())
                .map(|(i, _)| i)
                .collect::<Vec<_>>()
        };
        for (ms, trail, front) in [
            (300, 0, 0),
            (418, 0, 1),
            (618, 0, 4),
            (718, 0, 5),
            (818, 1, 6),
            (918, 3, 8),
            (1000, 4, 9),
            (1100, 5, 10),
            (1200, 6, 11),
            (1700, 0, 0),
            (1900 + 418, 0, 1),
        ] {
            assert_eq!(lit(ms), (trail..front).collect::<Vec<_>>(), "{ms} ms");
        }
        let frames: String = (0..9)
            .map(|i| spinner("", i * 100).to_string().chars().next().unwrap())
            .collect();
        assert_eq!(frames, "⣷⣯⣟⡿⢿⣻⣽⣾⣷");
    }

    #[test]
    fn failures_details_and_interruptions_match_the_recording() {
        let settings = settings(json!([{"steps": [
            {"type": "tool", "name": "Bash", "input": "ls nope", "output": "ls: nope: No such file or directory", "exit_code": 1, "ms": 0},
            {"type": "message", "text": "## Command Result\n\n- The **command** exited with code 1.\n\n```python\nimport os\n```"}
        ]}]));
        let mut playback = Playback::new("Antigravity CLI".into());
        playback.start("Run it", &settings);
        playback.advance(10);
        let closed = rows(&draw(&playback, &settings, (90, 44), 0, false));
        assert_eq!(closed[10], "● Ran (ls nope) failed (ctrl+o to expand)");
        assert_eq!(
            closed[12..17],
            [
                "   Command Result",
                "",
                "  • The command exited with code 1.",
                "",
                "    import os"
            ]
        );
        let buffer = draw(&playback, &settings, (90, 44), 0, true);
        let open = rows(&buffer);
        assert_eq!(buffer[(0, 10)].fg, Color::Red);
        assert_eq!(
            open[10..17],
            [
                "● Ran (ls nope) failed (ctrl+o to collapse)",
                "│ ● Bash(ls nope)",
                "│   ⎿  Command exited with code 1.",
                "│",
                "│      Command output:",
                "│      ls: nope: No such file or directory",
                "",
            ]
        );
        playback.history.push(Entry::Note("Interrupted".into()));
        let stopped = rows(&draw(&playback, &settings, (90, 44), 0, false));
        let at = stopped
            .iter()
            .position(|r| r == "  ⎿  Interrupted · What should Antigravity CLI do instead?")
            .unwrap();
        assert_eq!(stopped[at + 1], "─".repeat(90));
    }

    #[test]
    fn a_narrow_screen_stacks_the_header_as_recorded() {
        let playback = Playback::new("Antigravity CLI".into());
        let screen = rows(&draw(&playback, &settings(json!([])), (24, 24), 0, false));
        assert_eq!(screen[5], "  ▄▀▀      ▀▀▄");
        assert_eq!(
            screen[6..12],
            [
                "",
                "  Antigravity CLI 1.6.5",
                "  Google AI Ultra",
                "  Gemini Neon (XHigh)",
                "  /home/demo",
                "",
            ]
        );
        assert_eq!(screen[13], "> Auto mode: edits &...");
        assert_eq!(screen[15], "? for shortcuts");
        for (width, hint) in [
            (48, "auto-appr..."),
            (64, "(shift+tab ..."),
            (72, "to cycle)"),
        ] {
            let screen = rows(&draw(
                &playback,
                &settings(json!([])),
                (width, 24),
                0,
                false,
            ));
            let hint_row = screen.iter().find(|row| row.starts_with("> ")).unwrap();
            assert!(hint_row.ends_with(hint), "{width}: {hint_row}");
        }
    }

    #[test]
    fn a_full_or_small_screen_keeps_the_composer_and_the_newest_rows() {
        let text = (1..=80)
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let settings = settings(json!([{"steps": [{"type": "message", "text": text}]}]));
        let mut playback = Playback::new("Antigravity CLI".into());
        playback.start(
            "Count 한글 and keep wrapping this long question over several rows",
            &settings,
        );
        playback.advance(10);
        for (width, height) in [(90, 44), (40, 12), (12, 6), (4, 4)] {
            let screen = rows(&draw(&playback, &settings, (width, height), 0, false));
            assert!(
                screen[usize::from(height) - 3].starts_with('>'),
                "{width}x{height} {screen:?}"
            );
            if height > 6 {
                assert_eq!(screen[usize::from(height) - 6], "  80");
            }
        }
    }
}
