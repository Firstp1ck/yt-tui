//! Tabs widget rendering.
//!
//! Displays tab headers for switching between different video views.

use crate::app::{App, Tab};
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Widget},
};

/// Render the tabs widget.
///
/// # Arguments
/// * `app` - Application state
/// * `area` - Area to render in
/// * `buf` - Buffer to render to
///
/// The three tabs in display order.
pub const TAB_ORDER: [Tab; 3] = [Tab::CurrentView, Tab::Search, Tab::History];

/// Map a click column within the tabs area to the tab rendered there.
///
/// Tabs are rendered centered inside three equal columns, so hit-testing uses
/// the same equal-thirds split.
///
/// # Arguments
/// * `column` - Absolute terminal column of the click
/// * `area` - Area of the tabs widget (including borders)
///
/// # Returns
/// * `Option<Tab>` - Tab under the given column
pub fn tab_at_column(column: u16, area: Rect) -> Option<Tab> {
    let inner_x = area.x.saturating_add(1);
    let inner_width = area.width.saturating_sub(2);
    if inner_width == 0 || column < inner_x {
        return None;
    }
    let third = (inner_width / 3).max(1);
    let index = ((column - inner_x) / third).min(2) as usize;
    Some(TAB_ORDER[index])
}

/// # Details
/// Displays three tabs horizontally, each centered in a fixed third of the
/// width so mouse hit-testing can use the same equal-thirds split.
///
/// Highlights the active tab with different styling.
pub fn render_tabs(app: &App, area: Rect, buf: &mut Buffer) {
    let active_tab = app.active_tab();

    let block = Block::default().title("Tabs").borders(Borders::ALL);
    let inner = block.inner(area);
    Widget::render(block, area, buf);

    let labels = ["Current View", "Search", "History"];
    let columns = ratatui::layout::Layout::default()
        .direction(ratatui::layout::Direction::Horizontal)
        .constraints([
            ratatui::layout::Constraint::Ratio(1, 3),
            ratatui::layout::Constraint::Ratio(1, 3),
            ratatui::layout::Constraint::Ratio(1, 3),
        ])
        .split(inner);

    for ((label, tab), column) in labels.iter().zip(TAB_ORDER).zip(columns.iter()) {
        let is_active = tab == active_tab;
        let style = if is_active {
            Style::default()
                .fg(Color::Yellow)
                .bg(Color::Blue)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::Gray)
        };

        let tab_text = if is_active {
            format!("▶ {} ◀", label)
        } else {
            label.to_string()
        };

        let paragraph = Paragraph::new(Line::from(Span::styled(tab_text, style)))
            .alignment(ratatui::layout::Alignment::Center);
        Widget::render(paragraph, *column, buf);
    }
}
