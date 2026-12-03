//! Right-to-left text for egui.
//!
//! egui (0.38) shapes text with harfrust, so a single run of Arabic letters gets correct
//! joining and right-to-left glyph order. What it lacks is bidi: it lays sections and font runs
//! out left to right in logical order, which scrambles word order in Arabic and in mixed
//! Arabic/Latin names ("AR | الجزيرة HD").
//!
//! We run the Unicode bidi algorithm ourselves and build a [`LayoutJob`] whose sections are in
//! visual order. Inside right-to-left runs each cluster of RTL letters stays a separate section
//! in logical order (harfrust shapes and reverses it), while spaces and punctuation are emitted
//! one by one, mirrored, so font fallback can't reorder them. egui also wraps lines in visual
//! order, so multi-line RTL text is wrapped here before reordering.

use egui::text::{ByteIndex, LayoutJob, LayoutSection, TextFormat};
use egui::{Align, Color32, FontId, Label, Response, Ui};
use unicode_bidi::{bidi_class, get_base_direction, BidiClass, Direction, Level, ParagraphBidiInfo};

pub fn has_rtl(text: &str) -> bool {
    text.chars()
        .any(|c| matches!(bidi_class(c), BidiClass::R | BidiClass::AL))
}

/// Paragraph direction from the first strong character.
pub fn is_rtl(text: &str) -> bool {
    get_base_direction(text) == Direction::Rtl
}

fn joins_rtl_cluster(c: char) -> bool {
    matches!(
        bidi_class(c),
        BidiClass::R | BidiClass::AL | BidiClass::NSM | BidiClass::BN
    )
}

fn mirror(c: char) -> char {
    match c {
        '(' => ')',
        ')' => '(',
        '[' => ']',
        ']' => '[',
        '{' => '}',
        '}' => '{',
        '<' => '>',
        '>' => '<',
        '«' => '»',
        '»' => '«',
        other => other,
    }
}

/// Adds `text` as its own section. `LayoutJob::append` would merge it into the previous
/// section when the format matches, and egui then shapes the merged text as one run.
fn push_section(job: &mut LayoutJob, text: &str, format: &TextFormat) {
    let start = job.text.len();
    job.text.push_str(text);
    job.sections.push(LayoutSection::new(
        ByteIndex(start)..ByteIndex(job.text.len()),
        format.clone(),
    ));
}

fn append_rtl_run(job: &mut LayoutJob, run: &str, format: &TextFormat) {
    let mut pieces: Vec<&str> = Vec::new();
    let mut cluster_start: Option<usize> = None;
    for (i, c) in run.char_indices() {
        if joins_rtl_cluster(c) {
            cluster_start.get_or_insert(i);
            continue;
        }
        if let Some(start) = cluster_start.take() {
            pieces.push(&run[start..i]);
        }
        pieces.push(&run[i..i + c.len_utf8()]);
    }
    if let Some(start) = cluster_start {
        pieces.push(&run[start..]);
    }

    let mut buf = [0u8; 4];
    for piece in pieces.into_iter().rev() {
        let mut chars = piece.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) if !joins_rtl_cluster(c) => {
                push_section(job, mirror(c).encode_utf8(&mut buf), format);
            }
            _ => push_section(job, piece, format),
        }
    }
}

/// Appends one line (no newlines, logical order) in visual order.
fn append_line(job: &mut LayoutJob, line: &str, format: &TextFormat, base_rtl: bool) {
    if line.is_empty() {
        return;
    }
    let level = if base_rtl { Level::rtl() } else { Level::ltr() };
    let info = ParagraphBidiInfo::new(line, Some(level));
    let (levels, runs) = info.visual_runs(0..line.len());
    for run in runs {
        let text = &line[run.clone()];
        if levels[run.start].is_rtl() {
            append_rtl_run(job, text, format);
        } else {
            push_section(job, text, format);
        }
    }
}

/// A single-line job in visual order.
pub fn line_job(text: &str, font_id: FontId, color: Color32) -> LayoutJob {
    let format = TextFormat::simple(font_id, color);
    if !has_rtl(text) {
        return LayoutJob::single_section(text.to_owned(), format);
    }
    let mut job = LayoutJob::default();
    let line: String = text.chars().map(|c| if c == '\n' { ' ' } else { c }).collect();
    append_line(&mut job, &line, &format, is_rtl(text));
    job
}

/// Greedy word wrap in logical order, then per-line reordering. At most `max_lines` lines;
/// the last kept line gets an ellipsis at its logical end.
pub fn wrapped_job(
    ui: &Ui,
    text: &str,
    font_id: FontId,
    color: Color32,
    width: f32,
    max_lines: usize,
) -> LayoutJob {
    let format = TextFormat::simple(font_id.clone(), color);
    if !has_rtl(text) {
        let mut job = LayoutJob::simple(text.to_owned(), font_id, color, width);
        job.wrap.max_rows = max_lines;
        return job;
    }

    let base_rtl = is_rtl(text);
    let measure = |line: &str| -> f32 {
        let mut job = LayoutJob::default();
        append_line(&mut job, line, &format, base_rtl);
        ui.fonts_mut(|f| f.layout_job(job)).size().x
    };

    let mut lines: Vec<String> = Vec::new();
    'paragraphs: for paragraph in text.split('\n') {
        let mut current = String::new();
        for word in paragraph.split_inclusive(char::is_whitespace) {
            let candidate = format!("{current}{word}");
            if !current.is_empty() && measure(candidate.trim_end()) > width {
                lines.push(std::mem::take(&mut current).trim_end().to_owned());
                if lines.len() == max_lines {
                    break 'paragraphs;
                }
            }
            current.push_str(word);
        }
        lines.push(current.trim_end().to_owned());
        if lines.len() == max_lines {
            break;
        }
    }
    let consumed: usize = lines.iter().map(|l| l.chars().filter(|c| !c.is_whitespace()).count()).sum();
    let total = text.chars().filter(|c| !c.is_whitespace()).count();
    if consumed < total {
        if let Some(last) = lines.last_mut() {
            while !last.is_empty() && measure(&format!("{last}…")) > width {
                last.pop();
            }
            last.push('…');
        }
    }

    let mut job = LayoutJob::default();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            job.append("\n", 0.0, format.clone());
        }
        append_line(&mut job, line, &format, base_rtl);
    }
    job.halign = if base_rtl { Align::RIGHT } else { Align::LEFT };
    job
}

/// A label that renders Arabic and mixed-direction text correctly, right-aligned when the
/// text is right-to-left.
pub fn label(ui: &mut Ui, text: &str, font_id: FontId, color: Color32) -> Response {
    let rtl = is_rtl(text);
    let label = Label::new(line_job(text, font_id, color)).extend();
    if rtl {
        ui.add(label.halign(Align::RIGHT))
    } else {
        ui.add(label)
    }
}

/// A wrapped paragraph (plots, descriptions) using the full available width.
pub fn paragraph(ui: &mut Ui, text: &str, font_id: FontId, color: Color32, max_lines: usize) -> Response {
    let width = ui.available_width();
    let job = wrapped_job(ui, text, font_id, color, width, max_lines);
    let rtl = job.halign == Align::RIGHT;
    let label = Label::new(job);
    let label = if has_rtl(text) { label.extend() } else { label.wrap() };
    if rtl {
        ui.with_layout(egui::Layout::top_down(Align::Max), |ui| ui.add(label.halign(Align::RIGHT)))
            .inner
    } else {
        ui.add(label)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sections(text: &str) -> Vec<String> {
        let job = line_job(text, FontId::default(), Color32::WHITE);
        job.sections
            .iter()
            .map(|s| job.text[s.byte_range.start.0..s.byte_range.end.0].to_owned())
            .collect()
    }

    #[test]
    fn latin_is_untouched() {
        assert_eq!(sections("Hello World"), vec!["Hello World"]);
    }

    #[test]
    fn arabic_words_are_in_visual_order() {
        // Two words: the first logical word must end up rightmost (last section).
        assert_eq!(sections("مرحبا بكم"), vec!["بكم", " ", "مرحبا"]);
    }

    #[test]
    fn mixed_name_keeps_latin_prefix_left() {
        assert_eq!(
            sections("AR | الجزيرة HD"),
            vec!["AR | ", "الجزيرة", " HD"]
        );
    }

    #[test]
    fn numbers_stay_ltr_inside_arabic() {
        assert_eq!(sections("فيلم 2024"), vec!["2024", " ", "فيلم"]);
    }

    #[test]
    fn brackets_are_mirrored() {
        assert_eq!(sections("(مترجم)"), vec!["(", "مترجم", ")"]);
    }

    #[test]
    fn arabic_punctuation_is_its_own_section() {
        assert_eq!(sections("مرحبا، بكم"), vec!["بكم", " ", "،", "مرحبا"]);
    }
}
