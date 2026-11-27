//! Row form of a text's formatting marks, shared by the book and transcript
//! rows.

use domain::markup::{Marks, MarkupError, StyleSpan, TextStyle};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub(crate) enum StyleRow {
    Italic,
    Bold,
    Strikethrough,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct MarkRow {
    start: usize,
    end: usize,
    style: StyleRow,
}

pub(crate) fn rows(marks: &Marks) -> Vec<MarkRow> {
    marks
        .spans()
        .iter()
        .map(|span| MarkRow {
            start: span.range.start,
            end: span.range.end,
            style: match span.style {
                TextStyle::Italic => StyleRow::Italic,
                TextStyle::Bold => StyleRow::Bold,
                TextStyle::Strikethrough => StyleRow::Strikethrough,
            },
        })
        .collect()
}

pub(crate) fn rebuild(rows: Vec<MarkRow>) -> Result<Marks, MarkupError> {
    Marks::new(
        rows.into_iter()
            .map(|row| StyleSpan {
                range: row.start..row.end,
                style: match row.style {
                    StyleRow::Italic => TextStyle::Italic,
                    StyleRow::Bold => TextStyle::Bold,
                    StyleRow::Strikethrough => TextStyle::Strikethrough,
                },
            })
            .collect(),
    )
}
