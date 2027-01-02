//! Draws what `tui_state.rs` knows, as the Terminal layout in `main.slint` does: the pages by their keys, the track in
//! a frame, the page in another under it, and a line for the search or the keys. Only the terminal's own colours, and
//! of those only ones that read on a light and on a dark background; only signs that a bare console has too.

use drift_radio::Snapshot;
use ratatui::Frame;
use ratatui::buffer::{Buffer, CellWidth};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::widgets::{Block, Clear, Widget};
use unicode_segmentation::UnicodeSegmentation;

use crate::app::clock;
use crate::tui_field::Field;
use crate::tui_state::State;
use crate::{Section, TermKind, TermRow};

/// From this height on there is room for the frames.
const FRAMED: u16 = 14;
/// From this height on there is room for a line with the pages.
const HEADED: u16 = 18;
/// From this width on a row has more than the title and the length.
const ROOMY: u16 = 50;
/// From this width on it says that a song is from the playlist, as in the window.
const NAMES_PLAYLIST: u16 = 72;

const PLAIN: Style = Style::new();
const BOLD: Style = Style::new().add_modifier(Modifier::BOLD);
const DIM: Style = Style::new().add_modifier(Modifier::DIM);
const ACCENT: Style = Style::new().fg(Color::Cyan);
const ON: Style = ACCENT.add_modifier(Modifier::BOLD);
const HEART: Style = Style::new().fg(Color::Magenta);
const ERROR: Style = Style::new().fg(Color::Red);

/// A piece of a line.
type Piece = (String, Style);

/// How far things are scrolled, kept from one drawing to the next.
#[derive(Clone, Copy, Default)]
pub struct Scroll {
    /// The page's first line in sight.
    pub top: usize,
    /// The help's.
    pub help: usize,
    /// How far the help can go; none if all of it is in sight.
    pub help_most: usize,
    /// The field's first letter in sight.
    pub field: usize,
}

/// The letters of a text that a terminal shows, each with its columns.
fn letters(text: &str) -> impl Iterator<Item = (&str, u16)> {
    let shown = text.graphemes(true).filter(|letter| !letter.contains(char::is_control));
    shown.map(|letter| (letter, letter.cell_width())).filter(|(_, columns)| *columns > 0)
}

/// Each byte is a letter in a column of its own, as in most of what is drawn each second.
fn is_plain(text: &str) -> bool {
    text.bytes().all(|byte| matches!(byte, b' '..=b'~'))
}

fn columns(text: &str) -> u16 {
    if is_plain(text) {
        return u16::try_from(text.len()).unwrap_or(u16::MAX);
    }
    letters(text).fold(0, |sum, (_, columns)| sum.saturating_add(columns))
}

/// As much of a text as goes into `room` columns, with "…" where it is cut.
fn cut(text: &str, room: u16) -> String {
    if columns(text) <= room {
        if is_plain(text) {
            return text.to_owned();
        }
        return letters(text).map(|(letter, _)| letter).collect();
    }
    let mut left = room.saturating_sub(1);
    let fits = letters(text).map_while(|(letter, columns)| {
        left = left.checked_sub(columns)?;
        Some(letter)
    });
    let fits: String = fits.collect();
    if room == 0 { fits } else { format!("{}…", fits.trim_end()) }
}

/// A text in at most `most` lines, broken between words, and a word longer than a line between letters.
fn wrap(text: &str, room: u16, most: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut used = 0;
    for word in text.split_whitespace() {
        let width = columns(word);
        if let Some(line) = lines.last_mut().filter(|_| width.saturating_add(used + 1) <= room) {
            line.push(' ');
            line.push_str(word);
            used += 1 + width;
            continue;
        }
        if width <= room {
            lines.push(word.to_owned());
            used = width;
            continue;
        }
        lines.push(String::new());
        used = 0;
        for (letter, width) in letters(word) {
            if used > 0 && used + width > room {
                lines.push(String::new());
                used = 0;
            }
            if let Some(line) = lines.last_mut() {
                line.push_str(letter);
            }
            used += width;
        }
    }
    if lines.len() > most {
        // The last one is cut as it is drawn.
        let rest = lines.split_off(most.saturating_sub(1)).join(" ");
        lines.push(rest);
    }
    lines
}

/// Writes into the first line of `area` and returns what is left of it to the right.
fn put(buf: &mut Buffer, area: Rect, text: &str, style: Style) -> Rect {
    if area.is_empty() {
        return area;
    }
    let text = cut(text, area.width);
    buf.set_stringn(area.x, area.y, &text, area.width.into(), style);
    after(area, columns(&text))
}

fn put_all(buf: &mut Buffer, area: Rect, pieces: &[Piece]) -> Rect {
    pieces.iter().fold(area, |area, (text, style)| put(buf, area, text, *style))
}

/// `area` without its first columns.
fn after(area: Rect, columns: u16) -> Rect {
    let columns = columns.min(area.width);
    Rect { x: area.x + columns, width: area.width - columns, ..area }
}

/// The first columns of `area`.
fn first(area: Rect, columns: u16) -> Rect {
    Rect { width: columns.min(area.width), ..area }
}

/// `height` lines of `area`, or as many as it has, from the line `from`.
fn lines(area: Rect, from: u16, height: u16) -> Rect {
    let from = from.min(area.height);
    Rect { y: area.y + from, height: height.min(area.height - from), ..area }
}

/// Writes at the right end of `area`, if that leaves something for the rest, and returns the rest, a gap apart.
fn put_right(buf: &mut Buffer, area: Rect, pieces: &[Piece]) -> Rect {
    const GAP: u16 = 2;
    let width = pieces.iter().fold(0, |sum: u16, (text, _)| sum.saturating_add(columns(text)));
    if width == 0 || width.saturating_add(GAP) >= area.width {
        return area;
    }
    put_all(buf, after(area, area.width - width), pieces);
    first(area, area.width - width - GAP)
}

/// As many of `items`, three columns apart, as go into `room` whole.
fn fitting(items: Vec<Vec<Piece>>, room: u16) -> Vec<Piece> {
    let (mut pieces, mut left) = (Vec::new(), room);
    for item in items {
        let gap = if pieces.is_empty() { "" } else { "   " };
        let width = item.iter().fold(columns(gap), |sum, (text, _)| sum.saturating_add(columns(text)));
        let Some(rest) = left.checked_sub(width) else { break };
        left = rest;
        pieces.push((gap.to_owned(), PLAIN));
        pieces.extend(item);
    }
    pieces
}

/// Draws all of it, and notes how far it is scrolled.
pub fn draw(frame: &mut Frame, state: &mut State) {
    let mut scroll = state.scroll;
    let area = frame.area();
    let cursor = draw_all(frame.buffer_mut(), area, state, &mut scroll);
    if let Some(cursor) = cursor {
        frame.set_cursor_position(cursor);
    }
    state.scroll = scroll;
}

/// Returns where the terminal's own cursor goes, if it shows.
fn draw_all(buf: &mut Buffer, area: Rect, state: &State, scroll: &mut Scroll) -> Option<Position> {
    let framed = area.height >= FRAMED;
    let head = u16::from(area.height >= HEADED);
    // What is typed shows however little room there is.
    let last = u16::from(area.height >= if state.field.is_some() { 1 } else { 4 });
    let track = (area.height - head - last).min(if framed { 6 } else { 2 });
    // One row of the page stays, whatever goes wrong.
    let room = (area.height - head - last - track).saturating_sub(1);
    let errors = wrap(&state.view.error, area.width, usize::from(room.min(if framed { 3 } else { 1 })));
    let errors_height = u16::try_from(errors.len()).unwrap_or(0).min(room);
    let page = area.height - head - last - track - errors_height;

    draw_head(buf, lines(area, 0, head), state);
    if framed {
        draw_track(buf, lines(area, head, track), state);
    } else {
        draw_track_small(buf, lines(area, head, track), state);
    }
    draw_page(buf, lines(area, head + track, page), state, framed, scroll);
    for (line, text) in (head + track + page..).zip(&errors).take(errors_height.into()) {
        put(buf, lines(area, line, 1), text, ERROR);
    }
    let cursor = draw_last_line(buf, lines(area, area.height - last, last), state, scroll);
    if state.help {
        draw_help(buf, area, state, scroll);
    }
    cursor
}

/// The pages by their keys, the one that shows standing out, and how to get help and out.
fn draw_head(buf: &mut Buffer, area: Rect, state: &State) {
    let page = state.page();
    let item = |key: &str, name: String, section: Option<Section>| {
        let open = section == Some(page);
        let gap = if key.is_empty() { "" } else { " " };
        let (key_style, style) = if open { (ON, ON) } else { (PLAIN, DIM) };
        (vec![(format!("{key}{gap}"), key_style), (name, style)], open)
    };
    let name = |text: String| text.to_lowercase();
    let mut items = vec![
        item("g", name(state.tr("Home")), Some(Section::Home)),
        item("esc", name(state.tr("Up next")), Some(Section::UpNext)),
        item("f", name(state.tr("Liked")), Some(Section::Liked)),
        item("w", name(state.tr("Lyrics")), Some(Section::Lyrics)),
        item("/", name(state.tr("Search")), None),
    ];
    if state.searching() {
        items.push(item("", name(state.tr("Search results")), Some(Section::Results)));
    }
    if let Some(artist) = &state.view.artist {
        items.push(item("", cut(&artist.name, 16), Some(Section::Artist)));
    }
    let end = [("?  ".to_owned(), PLAIN), ("q ".to_owned(), PLAIN), (name(state.tr("Quit")), DIM)];
    let area = put_right(buf, area, &end);
    // The page that shows is named even where not all of them are.
    let wide = |items: &[(Vec<Piece>, bool)]| {
        let width = items.iter().flat_map(|(pieces, _)| pieces).map(|(text, _)| usize::from(columns(text)));
        width.sum::<usize>() + 3 * items.len().saturating_sub(1) > area.width.into()
    };
    while wide(&items)
        && let Some(at) = items.iter().rposition(|(_, open)| !open)
    {
        items.remove(at);
    }
    put_all(buf, area, &fitting(items.into_iter().map(|(pieces, _)| pieces).collect(), area.width));
}

/// Draws a frame with a name in it, and returns the place inside.
fn frame(buf: &mut Buffer, area: Rect, name: &str, line: Style, name_style: Style) -> Rect {
    let name = cut(name, area.width.saturating_sub(4));
    let name = if name.is_empty() { name } else { format!(" {name} ") };
    let block = Block::bordered().border_style(line).title(name).title_style(name_style);
    let inside = block.inner(area);
    block.render(area, buf);
    inside
}

/// The columns a frame and what keeps its lines off it take.
const SIDES: u16 = 5;

/// A frame's lines keep a little off its sides.
fn padded(area: Rect) -> Rect {
    let inside = after(area, 1);
    first(inside, inside.width.saturating_sub(2))
}

/// The playlist, genre or liked songs the radio's songs are from, as far as it has a name.
fn source(state: &State) -> String {
    if state.view.likes_radio { state.tr("Liked") } else { state.view.genre.clone() }
}

fn has_track(view: &Snapshot) -> bool {
    !view.current.id.is_empty()
}

/// Playing or paused.
fn sign(view: &Snapshot) -> &'static str {
    if view.playing { "►" } else { "║" }
}

/// The sign and the title.
fn title(state: &State) -> Vec<Piece> {
    let view = &state.view;
    if !has_track(view) {
        return vec![(state.tr("Nothing is playing"), DIM)];
    }
    // A track from a link has only its id until YouTube Music answers.
    let name = &view.current.title;
    let name = if name.is_empty() { (state.tr("Loading…"), DIM) } else { (name.clone(), BOLD) };
    vec![(format!("{} ", sign(view)), ON), name]
}

/// Said where the track is paused.
fn paused(state: &State) -> Piece {
    let shown = has_track(&state.view) && !state.view.playing;
    (if shown { state.tr("Pause").to_lowercase() } else { String::new() }, ON)
}

fn times(view: &Snapshot) -> String {
    let position = clock(view.position as f64);
    if view.duration > 0 { format!("{position} / {}", clock(view.duration as f64)) } else { position.into() }
}

fn like(state: &State) -> Vec<Piece> {
    if !has_track(&state.view) {
        Vec::new()
    } else if state.view.liked {
        vec![(format!("♥ {}", state.tr("liked")), HEART.add_modifier(Modifier::BOLD))]
    } else {
        vec![(format!("h {}", state.tr("like")), DIM)]
    }
}

/// What the keys switch, and how it is now.
fn switches(state: &State, room: u16) -> Vec<Piece> {
    let view = &state.view;
    let switch = |key: &str, name: String, on: bool| vec![(format!("{key} {name}"), if on { ON } else { DIM })];
    let volume = if view.volume > 0 {
        vec![("m ".to_owned(), DIM), (format!("{} {}%", state.tr("volume"), view.volume), PLAIN)]
    } else {
        vec![(format!("m {}", state.tr("muted")), HEART.add_modifier(Modifier::BOLD))]
    };
    let items = vec![
        volume,
        switch("r", state.tr("repeat"), view.repeat),
        switch("l", state.tr("level"), view.normalize),
        switch("d", "Discord".to_owned(), state.discord),
    ];
    fitting(items, room)
}

fn draw_track(buf: &mut Buffer, area: Rect, state: &State) {
    let view = &state.view;
    let name = if !has_track(view) {
        state.tr("The track")
    } else if !view.current.from_playlist {
        state.tr("Radio")
    } else {
        let source = source(state);
        if source.is_empty() { state.tr("From your playlist") } else { source }
    };
    let inside = padded(frame(buf, area, &name.to_lowercase(), DIM, PLAIN));

    let quality = if inside.width >= ROOMY { view.quality.clone() } else { String::new() };
    let paused = paused(state);
    let gap = if paused.0.is_empty() || quality.is_empty() { "" } else { "   " };
    let line = put_right(buf, lines(inside, 0, 1), &[paused, (gap.to_owned(), PLAIN), (quality, DIM)]);
    put_all(buf, line, &title(state));

    let inside = after(inside, 2);
    if has_track(view) {
        let line = put_right(buf, lines(inside, 1, 1), &like(state));
        put(buf, line, &view.current.artist, PLAIN);
        let line = put_right(buf, lines(inside, 2, 1), &[(times(view), PLAIN)]);
        draw_bar(buf, line, view);
    }
    put_all(buf, lines(inside, 3, 1), &switches(state, inside.width));
}

/// How far the track is.
fn draw_bar(buf: &mut Buffer, area: Rect, view: &Snapshot) {
    let (width, duration) = (i64::from(area.width), view.duration.max(1));
    let played = view.position.clamp(0, duration) * width / duration;
    let played = if view.duration > 0 { usize::try_from(played).unwrap_or(0) } else { 0 };
    let rest = put(buf, area, &"═".repeat(played), ACCENT);
    put(buf, rest, &"─".repeat(rest.width.into()), DIM);
}

/// The track in two lines, where there is no room for more.
fn draw_track_small(buf: &mut Buffer, area: Rect, state: &State) {
    let view = &state.view;
    let shown = has_track(view);
    let paused = if area.width >= ROOMY { paused(state) } else { (String::new(), PLAIN) };
    let gap = if paused.0.is_empty() { "" } else { "   " };
    let times = if shown { times(view) } else { String::new() };
    let line = put_right(buf, lines(area, 0, 1), &[paused, (gap.to_owned(), PLAIN), (times, PLAIN)]);
    let line = put_all(buf, line, &title(state));
    if shown {
        put(buf, after(line, 2), &view.current.artist, DIM);
    }
    let line = after(lines(area, 1, 1), 2);
    let line = if area.width >= ROOMY { put_right(buf, line, &like(state)) } else { line };
    put_all(buf, line, &switches(state, line.width));
}

/// What the page is called.
fn page_name(state: &State) -> String {
    let name = |text: String| text.to_lowercase();
    match state.page() {
        Section::Home => name(state.tr("Home")),
        Section::Liked => name(state.tr("Liked")),
        Section::Lyrics => name(state.tr("Lyrics")),
        Section::Artist => state.view.artist.as_ref().map(|artist| artist.name.clone()).unwrap_or_default(),
        Section::Results if state.query.is_empty() => name(state.tr("Search results")),
        Section::Results => format!("{}: {}", name(state.tr("Search results")), state.query),
        Section::UpNext | Section::Track => name(state.tr("Up next")),
    }
}

/// What the rows of a page have in common.
struct Look<'a> {
    /// The columns before the title: the times on Up next, a mark on the other pages.
    before: u16,
    /// The songs have a heart if they are liked.
    hearts: bool,
    /// Before what plays.
    sign: &'a str,
    /// What the songs of the radio's own are from.
    source: String,
}

fn draw_page(buf: &mut Buffer, area: Rect, state: &State, framed: bool, scroll: &mut Scroll) {
    let area = if framed {
        let number = state.picked().map(|row| format!(" {}/{}", row.nth, state.total)).unwrap_or_default();
        let room = area.width.saturating_sub(4).saturating_sub(columns(&number));
        frame(buf, area, &format!("{}{number}", cut(&page_name(state), room)), ACCENT, ON)
    } else {
        area
    };
    let inside = if framed { padded(area) } else { area };
    let timed = state.page() == Section::UpNext;
    let source = source(state);
    let look = Look {
        before: if !timed {
            2
        } else if inside.width < ROOMY {
            0
        } else {
            6
        },
        hearts: timed,
        sign: sign(&state.view),
        source: if source.is_empty() { state.tr("playlist") } else { source },
    };
    // The line each row begins on, and the one after the last.
    let mut starts = Vec::with_capacity(state.rows.len() + 1);
    let end = state.rows.iter().fold(0, |at, row| {
        starts.push(at);
        at + row_height(row, inside.width, &look)
    });
    starts.push(end);
    scroll.top = scrolled(state, &starts, area.height.into(), scroll.top);

    let first_row = starts.partition_point(|start| *start <= scroll.top).saturating_sub(1);
    for (at, row) in state.rows.iter().enumerate().skip(first_row) {
        let (from, to) = (starts[at].max(scroll.top) - scroll.top, starts[at + 1].saturating_sub(scroll.top));
        let Some(from) = u16::try_from(from).ok().filter(|from| *from < area.height) else { break };
        let height = u16::try_from(to).unwrap_or(u16::MAX) - from;
        let picked = state.cursor == Some(at);
        let above = scroll.top.saturating_sub(starts[at]);
        draw_row(buf, lines(inside, from, height), row, above, picked, &look);
        if picked {
            buf.set_style(lines(area, from, height), Style::new().add_modifier(Modifier::REVERSED));
        }
    }
}

/// The lines of a row that is read whole, however long it is; the others have one line each, whatever goes into it.
fn wrapped(row: &TermRow, width: u16, look: &Look) -> Option<Vec<String>> {
    let room = match row.kind {
        TermKind::Note => width,
        TermKind::Lyric => width.saturating_sub(look.before),
        _ => return None,
    };
    Some(wrap(&row.title, room, usize::MAX))
}

/// How many lines a row takes. A page may have a thousand of them, so a text is only broken if it may need that.
fn row_height(row: &TermRow, width: u16, look: &Look) -> usize {
    // A letter has no more columns than bytes.
    if row.title.len() <= width.saturating_sub(look.before).into() {
        return 1;
    }
    wrapped(row, width, look).map_or(1, |lines| lines.len().max(1))
}

/// The first line in sight. It changes only as far as it must for the cursor to be in sight, with the headings over it
/// if there is room, but in the lyrics the line the cursor follows is in the middle.
fn scrolled(state: &State, starts: &[usize], height: usize, top: usize) -> usize {
    let total = starts.last().copied().unwrap_or(0);
    let most = total.saturating_sub(height);
    let top = top.min(most);
    let (Some(cursor), Some(row)) = (state.cursor, state.picked()) else { return top };
    let (start, end) = (starts[cursor], starts[cursor + 1]);
    if state.follows() {
        return ((start + end).saturating_sub(height) / 2).min(start).min(most);
    }
    let headings = usize::try_from(row.above).map_or(0, |above| starts[above + 1]);
    // What is said under the last row has no other way into sight.
    let end = if row.below < 0 { total } else { end };
    top.min(headings).max(end.saturating_sub(height)).min(start)
}

/// A row of the page from its line `above` on: when it starts or a mark, the title, the artist, whose playlist, a
/// heart, the length. All of the row the cursor is on is in one colour, as it is drawn the other way round.
fn draw_row(buf: &mut Buffer, area: Rect, row: &TermRow, above: usize, picked: bool, look: &Look) {
    const LENGTH: u16 = 5;
    let style = |style: Style| if picked { PLAIN } else { style };
    let title = if row.current { style(ACCENT).add_modifier(Modifier::BOLD) } else { PLAIN };
    let starts_radio =
        matches!(row.kind, TermKind::PlayArtist | TermKind::AllLiked | TermKind::Playlist | TermKind::FoundAll);
    let mark = if row.current {
        look.sign
    } else if starts_radio {
        "►"
    } else {
        &row.time
    };
    let mark_style = if row.time.is_empty() || row.current { title } else { style(DIM) };
    if look.before > 0 && above == 0 && !matches!(row.kind, TermKind::Heading | TermKind::Note) {
        put(buf, first(area, look.before - 1), mark, mark_style);
    }
    let rest = after(area, look.before);
    if let Some(text) = wrapped(row, area.width, look) {
        let (rest, style) = if row.kind == TermKind::Note { (area, DIM) } else { (rest, title) };
        for (line, text) in (0..area.height).zip(text.iter().skip(above)) {
            put(buf, lines(rest, line, 1), text, style);
        }
        return;
    }
    if row.kind == TermKind::Heading {
        put(buf, area, &format!("── {}", row.title), DIM);
        return;
    }

    let place = after(area, area.width - columns(&row.length).min(area.width));
    put(buf, place, &row.length, style(DIM));
    let length = columns(&row.length).max(LENGTH).min(area.width);
    let bare = row.details.is_empty() && row.share < 0.0 && !row.from_playlist;
    if area.width < ROOMY || (bare && !look.hearts) {
        let length = if row.length.is_empty() && !look.hearts { 0 } else { length + 1 };
        put(buf, first(rest, rest.width.saturating_sub(length)), &row.title, title);
        return;
    }
    let (rest, heart) = (first(rest, rest.width - length - 3), after(rest, rest.width - length - 2));
    if row.liked && look.hearts {
        put(buf, heart, "♥", style(HEART));
    }
    let wide = rest.width * 5 / 9;
    put(buf, first(rest, wide), &row.title, title);
    let mut details = after(rest, wide + 1);
    if row.share >= 0.0 {
        // How often it played, next to the song played most.
        let bar = (f32::from(details.width) * row.share).ceil() as usize;
        put(buf, details, &"█".repeat(bar.min(details.width.into())), style(ACCENT));
        return;
    }
    if row.from_playlist && area.width >= NAMES_PLAYLIST {
        details = put_right(buf, details, &[(cut(&look.source, 14), style(ACCENT))]);
    }
    put(buf, details, &row.details, style(DIM));
}

/// The search field, or what was just done, or the keys; beside it what Drift is busy with. Returns where the field's
/// cursor is.
fn draw_last_line(buf: &mut Buffer, area: Rect, state: &State, scroll: &mut Scroll) -> Option<Position> {
    let status = |buf: &mut Buffer, room: u16| put_right(buf, area, &[(cut(&state.view.status, room), DIM)]);
    if let Some(field) = &state.field {
        let area = if area.width >= ROOMY { status(buf, area.width / 2) } else { area };
        return draw_field(buf, area, field, &mut scroll.field);
    }
    if let Some(link) = state.copied() {
        // The link itself is what matters, for whoever has to copy it by hand.
        let said = format!("{}   ", state.tr("Link copied"));
        let room = area.width.saturating_sub(columns(link));
        let rest = if columns(&said) <= room { put(buf, area, &said, PLAIN) } else { area };
        let rest = put(buf, rest, link, ACCENT);
        put_right(buf, after(rest, 2), &[(state.view.status.clone(), DIM)]);
        return None;
    }
    let undo = state.undo();
    let left = match undo {
        // The keys are only said where there is room left.
        None => status(buf, area.width.saturating_sub(3)),
        Some(_) if area.width >= ROOMY => status(buf, area.width / 2),
        // What can be undone goes before it where there isn't room for both.
        Some(_) => area,
    };
    if let Some(text) = undo {
        let key = [("   z ".to_owned(), ON), (state.tr("Undo").to_lowercase(), PLAIN)];
        let room = key.iter().fold(left.width, |room, (text, _)| room.saturating_sub(columns(text)));
        let rest = put(buf, first(left, room), &text, PLAIN);
        put_all(buf, after(left, rest.x - left.x), &key);
        return None;
    }
    let hint = |key: &str, does: String| vec![(format!("{key} "), PLAIN), (does, DIM)];
    let mut keys = vec![hint("j k", state.tr("pick")), hint("enter", state.tr("play")), hint("← →", state.tr("seek"))];
    if state.page() != Section::Results {
        keys.push(hint("↑ ↓", state.tr("volume")));
    }
    put_all(buf, left, &fitting(keys, left.width));
    None
}

/// The text from the letter `from` on, which moves as far as it must for the cursor to be in sight.
fn draw_field(buf: &mut Buffer, area: Rect, field: &Field, from: &mut usize) -> Option<Position> {
    let area = put(buf, area, "/ ", ON);
    if area.is_empty() {
        return None;
    }
    let room = usize::from(area.width);
    let text: Vec<&str> = field.text().graphemes(true).collect();
    let width = |letter: &&str| usize::from(letter.cell_width());
    let cursor = field.cursor();
    *from = (*from).min(cursor);
    // The cursor is on the letter after it, or past the last.
    let under = text.get(cursor).map_or(1, width).max(1);
    let mut before = text[*from..cursor].iter().map(width).sum::<usize>();
    while before + under > room && *from < cursor {
        before -= width(&text[*from]);
        *from += 1;
    }
    // Nothing is out of sight on the left while there is room for it on the right.
    let mut shown = text[*from..].iter().map(width).sum::<usize>() + 1;
    while *from > 0 && shown + width(&text[*from - 1]) <= room {
        *from -= 1;
        shown += width(&text[*from]);
        before += width(&text[*from]);
    }
    let mut left = room;
    let fits = text[*from..].iter().map_while(|letter| {
        left = left.checked_sub(width(letter))?;
        Some(*letter)
    });
    put(buf, area, &fits.collect::<String>(), PLAIN);
    Some(Position::new(area.x + u16::try_from(before).unwrap_or(0), area.y))
}

/// The keys and what each does now, as in the window. Two short ones share a line, so that all go into 24.
fn help(state: &State) -> Vec<Vec<(String, String)>> {
    let view = &state.view;
    let key = |key: &str, does: String| (key.to_owned(), does);
    vec![
        vec![(state.tr("Space"), state.tr("Play or pause"))],
        vec![key("N  P", state.tr("Next or previous track"))],
        vec![key("X", state.tr("Never play this track again"))],
        vec![key("Z", state.tr("Undo a removal or “never play again”"))],
        vec![key("H", if view.liked { state.tr("Remove this track from Liked") } else { state.tr("Like this track") })],
        vec![key("C", state.tr("Copy a link to this track"))],
        vec![key("F", state.tr("Liked songs and their radio"))],
        vec![key("W", state.tr("This track's lyrics"))],
        vec![key("A", state.tr("This track's artist"))],
        vec![key("← →", state.tr("Seek 10 seconds")), key("↑ ↓", state.tr("Volume"))],
        vec![key("M", if view.volume == 0 { state.tr("Unmute") } else { state.tr("Mute") })],
        vec![key("R", if view.repeat { state.tr("Stop repeating this track") } else { state.tr("Repeat this track") })],
        vec![key(
            "L",
            if view.normalize {
                state.tr("Stop leveling the loudness of tracks")
            } else {
                state.tr("Level the loudness of tracks")
            },
        )],
        vec![key("/  Ctrl+F", state.tr("Search or change playlist"))],
        vec![key("G", state.tr("Home: your most played, moods and genres"))],
        vec![key("Enter", state.tr("Search, or play the picked song"))],
        vec![key("J  K", state.tr("Next or previous row"))],
        vec![key("Esc", state.tr("Close search results, go to Up next"))],
        vec![key(
            "D",
            if state.discord { state.tr("Hide the track from Discord") } else { state.tr("Show the track in Discord") },
        )],
        vec![key(
            "S",
            if view.cookies.is_empty() {
                state.tr("Premium quality: sign in through a browser")
            } else {
                state.tr_with("Signed in through %1 (S: next browser)", &view.cookies)
            },
        )],
        vec![key("?", state.tr("Show shortcuts")), key("Q", state.tr("Quit"))],
    ]
}

/// The help's lines in this many columns: what doesn't fit goes on in the next line.
fn help_lines(rows: &[Vec<(String, String)>], room: u16) -> Vec<Vec<Piece>> {
    const GAP: u16 = 2;
    let widest = |texts: &mut dyn Iterator<Item = &String>| texts.map(|text| columns(text)).max().unwrap_or(0);
    let keys = widest(&mut rows.iter().filter_map(|row| row.first()).map(|(key, _)| key)) + GAP;
    // Where the second of a line begins.
    let second = keys + widest(&mut rows.iter().filter(|row| row.len() > 1).map(|row| &row[0].1)) + 2 * GAP;
    let padded = |text: &str, width: u16| format!("{text}{}", " ".repeat((width - columns(text).min(width)).into()));
    let mut lines = Vec::new();
    for row in rows {
        if let [(key, does), (key2, does2)] = &row[..]
            && second + columns(key2) + GAP + columns(does2) <= room
        {
            let gap = " ".repeat(GAP.into());
            lines.push(vec![
                (padded(key, keys), BOLD),
                (padded(does, second - keys), PLAIN),
                (format!("{key2}{gap}"), BOLD),
                (does2.clone(), PLAIN),
            ]);
            continue;
        }
        for (key, does) in row {
            for (at, text) in wrap(does, room.saturating_sub(keys), usize::MAX).into_iter().enumerate() {
                lines.push(vec![(padded(if at == 0 { key } else { "" }, keys), BOLD), (text, PLAIN)]);
            }
        }
    }
    lines
}

/// The keys in a box over the middle of the screen.
fn draw_help(buf: &mut Buffer, area: Rect, state: &State, scroll: &mut Scroll) {
    let text = help_lines(&help(state), area.width.saturating_sub(SIDES));
    let wide = text.iter().map(|line| line.iter().fold(0, |sum, (text, _)| sum + columns(text))).max().unwrap_or(0);
    let width = (wide + SIDES).min(area.width);
    let height = u16::try_from(text.len() + 2).unwrap_or(u16::MAX).min(area.height);
    let place = Rect { x: area.x + (area.width - width) / 2, y: area.y + (area.height - height) / 2, width, height };
    // A wide letter that begins just outside would show over the frame.
    for y in place.top()..place.bottom() {
        if let Some(cell) = place.x.checked_sub(1).and_then(|x| buf.cell_mut((x, y)))
            && cell.symbol().cell_width() > 1
        {
            cell.set_symbol(" ");
        }
    }
    Clear.render(place, buf);
    let room = usize::from(height.saturating_sub(2));
    scroll.help_most = text.len().saturating_sub(room);
    scroll.help = scroll.help.min(scroll.help_most);
    let more = if scroll.help_most > 0 { "   ↑ ↓" } else { "" };
    let name = format!("{}{more}", state.tr("Keyboard shortcuts").to_lowercase());
    let inside = padded(frame(buf, place, &name, ACCENT, ON));
    for (line, pieces) in (0..inside.height).zip(text.iter().skip(scroll.help)) {
        put_all(buf, lines(inside, line, 1), pieces);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::Arc;
    use std::time::Instant;

    use chrono::{NaiveDate, NaiveDateTime};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use drift_core::{Artist, Lyrics, Playlist, Tile, Track};
    use drift_radio::engine::{GenreSection, LyricsState, Undo, changed};
    use drift_radio::i18n::I18n;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;

    fn time() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, 29).and_then(|day| day.and_hms_opt(21, 0, 0)).expect("a time")
    }

    fn song(id: &str, title: &str, artist: &str, duration: f64) -> Track {
        Track { duration, ..Track::new(id, title, artist) }
    }

    fn playing() -> Snapshot {
        let playlist = |track| Track { from_playlist: true, ..track };
        Snapshot {
            current: playlist(song("a", "Waka Waka (This Time for Africa)", "Shakira", 225.0)),
            playing: true,
            liked: true,
            position: 83,
            duration: 225,
            volume: 80,
            repeat: false,
            normalize: true,
            quality: "Opus 256 kbps".into(),
            status: "Loading playlist…".into(),
            likes: Arc::new(vec![song("b", "", "", 0.0)]),
            upcoming: Arc::new(vec![
                song("b", "Группа крови", "Кино", 285.0),
                playlist(song("c", "月亮代表我的心月亮代表我的心月亮代表我的心", "邓丽君", 200.0)),
                song("d", "Cafe\u{301} \u{1b}[31mdel\u{7} Mar", "Someone with a name too long for its place", 6000.0),
                song("e", "Dynamite", "BTS", 0.0),
            ]),
            ..Snapshot::default()
        }
    }

    fn state(view: Snapshot, language: &str) -> State {
        let mut state = State::new(I18n::new(language), true, Section::UpNext);
        state.hear(Arc::new(view), Instant::now(), time());
        state
    }

    fn drawn(state: &mut State, width: u16, height: u16) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("a terminal");
        terminal.draw(|frame| draw(frame, state)).expect("a drawing");
        terminal.backend().buffer().clone()
    }

    /// The lines as a terminal shows them: a wide letter hides the cell after it.
    fn text(buf: &Buffer) -> Vec<String> {
        let line = |y| {
            let (mut line, mut x) = (String::new(), 0);
            while x < buf.area.width {
                let symbol = buf[(x, y)].symbol();
                line.push_str(symbol);
                x += symbol.cell_width().max(1);
            }
            line
        };
        (0..buf.area.height).map(line).collect()
    }

    fn shown(state: &mut State, width: u16, height: u16) -> Vec<String> {
        text(&drawn(state, width, height))
    }

    /// The style of the cell where this text begins.
    fn style_of(buf: &Buffer, what: &str) -> Style {
        let places = (0..buf.area.height).flat_map(|y| (0..buf.area.width).map(move |x| (x, y)));
        let begins = |(x, y): &(u16, u16)| {
            let rest: String = (*x..buf.area.width).map(|x| buf[(x, *y)].symbol()).collect();
            rest.starts_with(what)
        };
        buf[places.into_iter().find(begins).unwrap_or_else(|| panic!("no {what}"))].style()
    }

    #[test]
    fn the_screen_of_80_by_24() {
        let screen = shown(&mut state(playing(), "en"), 80, 24);
        let expected = [
            "g home   esc up next   f liked   w lyrics   / search                   ?  q quit",
            "┌ from your playlist ──────────────────────────────────────────────────────────┐",
            "│ ► Waka Waka (This Time for Africa)                            Opus 256 kbps  │",
            "│   Shakira                                                           ♥ liked  │",
            "│   ══════════════════════──────────────────────────────────────  1:23 / 3:45  │",
            "│   m volume 80%   r repeat   l level   d Discord                              │",
            "└──────────────────────────────────────────────────────────────────────────────┘",
            "┌ up next 1/5 ─────────────────────────────────────────────────────────────────┐",
            "│ ►     Waka Waka (This Time for Africa)  Shakira                        3:45  │",
            "│ 21:02 Группа крови                      Кино                        ♥  4:45  │",
            "│ 21:07 月亮代表我的心月亮代表我的心月亮… 邓丽君             playlist    3:20  │",
            "│ 21:10 Cafe\u{301} [31mdel Mar                  Someone with a name too l…   100:00  │",
            "│ 22:50 Dynamite                          BTS                                  │",
        ];
        assert_eq!(screen[..expected.len()], expected);
        assert_eq!(screen[23], "j k pick   enter play   ← → seek   ↑ ↓ volume                  Loading playlist…");
    }

    #[test]
    fn the_same_in_russian() {
        let screen = shown(&mut state(Snapshot { playing: false, volume: 0, ..playing() }, "ru"), 80, 24);
        let expected = [
            "g главная   esc далее   f любимые   w текст   / найти                 ?  q выйти",
            "┌ из вашего плейлиста ─────────────────────────────────────────────────────────┐",
            "│ ║ Waka Waka (This Time for Africa)                    пауза   Opus 256 kbps  │",
            "│   Shakira                                                        ♥ нравится  │",
            "│   ══════════════════════──────────────────────────────────────  1:23 / 3:45  │",
            "│   m без звука   r повтор   l выравнивание   d Discord                        │",
            "└──────────────────────────────────────────────────────────────────────────────┘",
            "┌ далее 1/5 ───────────────────────────────────────────────────────────────────┐",
            "│ ║     Waka Waka (This Time for Africa)  Shakira                        3:45  │",
            // Nobody knows when the next one starts while this one is paused.
            "│       Группа крови                      Кино                        ♥  4:45  │",
        ];
        assert_eq!(screen[..expected.len()], expected);
    }

    #[test]
    fn a_small_terminal_has_no_frames() {
        assert_eq!(
            shown(&mut state(Snapshot { status: String::new(), ..playing() }, "en"), 40, 7),
            [
                "► Waka Waka (This Time for…  1:23 / 3:45",
                "  m volume 80%   r repeat   l level     ",
                "Waka Waka (This Time for Africa)    3:45",
                "Группа крови                        4:45",
                "月亮代表我的心月亮代表我的心月亮…   3:20",
                "Cafe\u{301} [31mdel Mar                  100:00",
                "j k pick   enter play   ← → seek        ",
            ]
        );
    }

    #[test]
    fn without_a_track_it_says_what_to_do() {
        let screen = shown(&mut state(Snapshot { volume: 80, ..Snapshot::default() }, "en"), 60, 14);
        assert_eq!(screen[0], "┌ the track ───────────────────────────────────────────────┐");
        assert_eq!(screen[1], "│ Nothing is playing                                       │");
        assert_eq!(screen[4], "│   m volume 80%   r repeat   l level   d Discord          │");
        assert_eq!(screen[6], "┌ up next ─────────────────────────────────────────────────┐");
        assert_eq!(screen[7], "│ Paste a playlist link or search for a song               │");
        // One from a link, whose title is yet to come.
        let screen = shown(&mut state(Snapshot { current: Track::new("a", "", ""), ..playing() }, "en"), 60, 14);
        assert!(screen[1].starts_with("│ ► Loading…  "));
    }

    #[test]
    fn what_can_be_undone_takes_the_keys_place() {
        let mut state = state(playing(), "en");
        let undo =
            Some(Undo { title: "A song whose title is rather long, as some of them are".into(), disliked: true });
        let view = Snapshot { undo, changed: changed::UNDO, ..playing() };
        state.hear(Arc::new(view), Instant::now(), time());
        let mut last = |width| shown(&mut state, width, 24)[23].clone();
        assert_eq!(
            last(100).trim_end(),
            "“A song whose title is rather long, as so…” won't play again   z undo              Loading playlist…"
        );
        assert_eq!(last(60), "“A song whose title is rather l…   z undo  Loading playlist…");
        assert_eq!(last(40), "“A song whose title is rather…   z undo ");
    }

    #[test]
    fn a_long_status_takes_the_keys_place() {
        let status = "Signed in to YouTube through Firefox: Premium quality from the next track.";
        let mut state = state(Snapshot { status: status.into(), ..playing() }, "en");
        assert_eq!(shown(&mut state, 90, 24)[23], format!("j k pick        {status}"));
        assert_eq!(shown(&mut state, 60, 24)[23], "   Signed in to YouTube through Firefox: Premium quality fr…");
    }

    #[test]
    fn an_error_takes_only_the_lines_it_needs() {
        let error = |error: &str| {
            let screen = shown(&mut state(Snapshot { error: error.into(), ..playing() }, "en"), 40, 24);
            let from = screen.iter().rposition(|line| line.starts_with('└')).expect("the page's frame") + 1;
            screen[from..23].iter().map(|line| line.trim_end().to_owned()).collect::<Vec<_>>()
        };
        assert_eq!(error(""), [""; 0]);
        assert_eq!(error("Couldn't connect to mpv."), ["Couldn't connect to mpv."]);
        assert_eq!(
            error(&"mpv stopped unexpectedly. Press N to try the next track. ".repeat(3)),
            [
                "mpv stopped unexpectedly. Press N to try",
                "the next track. mpv stopped",
                "unexpectedly. Press N to try the next t…"
            ]
        );
        // Where there is little room for the page, it keeps a row.
        let screen = shown(&mut state(Snapshot { error: "Couldn't connect to mpv.".into(), ..playing() }, "en"), 40, 5);
        assert!(screen[2].starts_with("Waka Waka") && screen[3].starts_with("Couldn't connect"));
    }

    #[test]
    fn the_page_goes_with_the_cursor() {
        let songs = (0..40).map(|i| song(&format!("s{i}"), &format!("Song {i}"), "Artist", 60.0)).collect();
        let mut state = state(Snapshot { upcoming: Arc::new(songs), ..playing() }, "en");
        // Ten rows are in sight: 20 lines without the first, the track's frame, the page's own and the last.
        let mut press = |letter: char, times: usize| {
            for _ in 0..times {
                state.key(KeyEvent::new(KeyCode::Char(letter), KeyModifiers::NONE), Instant::now());
            }
            let buf = drawn(&mut state, 80, 20);
            let picked = (0..20).find(|y| buf[(1, *y)].modifier.contains(Modifier::REVERSED)).expect("the cursor");
            // The whole row is.
            assert!((1..79).all(|x| buf[(x, picked)].modifier.contains(Modifier::REVERSED)));
            assert!(![0, 79].iter().any(|x| buf[(*x, picked)].modifier.contains(Modifier::REVERSED)));
            (picked - 8, state.scroll.top)
        };
        assert_eq!(press('j', 9), (9, 0));
        assert_eq!(press('j', 5), (9, 5));
        assert_eq!(press('k', 5), (4, 5));
        assert_eq!(press('k', 5), (0, 4));
        assert_eq!(press('j', 99), (9, 31));
        assert_eq!(press('k', 99), (0, 0));
    }

    #[test]
    fn what_is_on_stands_out() {
        let buf = drawn(&mut state(playing(), "en"), 80, 24);
        for (what, on) in [("r repeat", false), ("l level", true), ("d Discord", true)] {
            let modifier = style_of(&buf, what).add_modifier;
            assert_eq!((modifier.contains(Modifier::BOLD), modifier.contains(Modifier::DIM)), (on, !on), "{what}");
        }
        assert_eq!(style_of(&buf, "♥ liked").fg, Some(Color::Magenta));
        let buf = drawn(&mut state(Snapshot { liked: false, ..playing() }, "en"), 80, 24);
        assert!(style_of(&buf, "h like").add_modifier.contains(Modifier::DIM));
    }

    #[test]
    fn its_colours_read_on_a_light_and_a_dark_background() {
        let mut colours = HashSet::new();
        for view in [
            playing(),
            Snapshot { playing: false, volume: 0, repeat: true, error: "An error".into(), ..playing() },
            Snapshot::default(),
        ] {
            for (width, height) in [(80, 24), (40, 10)] {
                let buf = drawn(&mut state(view.clone(), "en"), width, height);
                colours.extend(buf.content().iter().flat_map(|cell| [cell.fg, cell.bg]));
            }
        }
        for page in PAGES {
            let mut state = on(page, everything(), "en");
            for keys in [&[][..], &[KeyCode::Char('?')], &[KeyCode::Char('/'), KeyCode::Char('x')]] {
                press(&mut state, keys);
                let buf = drawn(&mut state, 80, 24);
                colours.extend(buf.content().iter().flat_map(|cell| [cell.fg, cell.bg]));
            }
        }
        assert_eq!(colours, HashSet::from([Color::Reset, Color::Cyan, Color::Magenta, Color::Red]));
    }

    fn tile(title: &str, details: &str) -> Tile {
        Tile { id: title.into(), title: title.into(), details: details.into(), ..Tile::default() }
    }

    /// Something of everything, but nothing to say in the last line.
    fn everything() -> Snapshot {
        let section = |title: &str, genres: &[&str]| GenreSection {
            title: title.into(),
            genres: genres.iter().enumerate().map(|(at, genre)| ((*genre).into(), at)).collect(),
        };
        let playlist =
            |title: &str| Playlist { id: title.into(), title: title.into(), details: "Drift • 10K views".into() };
        let artist = Artist {
            name: "竹内まりやとその仲間たち".into(),
            details: "1.2M monthly audience".into(),
            playlist: "PL".into(),
            songs: vec![song("s", "Plastic Love", "竹内まりやとその仲間たち", 298.0)],
            releases: vec![tile("Variety", "1984")],
            similar: vec![tile("杏里", "300K monthly audience")],
            ..Artist::default()
        };
        let words = [
            "♪",
            "A line of the song",
            "A long line, which goes on for a good while and so takes more than one row",
            "",
        ];
        let lyrics = Lyrics {
            lines: words.iter().cycle().take(40).map(|line| (*line).to_owned()).collect(),
            starts: (0..40).map(f64::from).collect(),
            source: "Source: Musixmatch".into(),
        };
        Snapshot {
            playlist_url: "https://x?list=1".into(),
            most_played: Arc::new(vec![song("b", "Группа крови", "Кино", 285.0), song("e", "Dynamite", "BTS", 0.0)]),
            plays: Arc::new(vec![11, 3]),
            liked_artists: Arc::new(vec![tile("Кино", "")]),
            genres: Arc::new(vec![section("Moods & moments", &["Chill", "Focus"]), section("Genres", &["Metal"])]),
            results: Arc::new(vec![
                song("a", "Waka Waka (This Time for Africa)", "Shakira", 225.0),
                song("f", "夜に駆ける", "YOASOBI", 261.0),
            ]),
            artists: Arc::new(vec![tile("Кино", "1.2M monthly audience")]),
            playlists: Arc::new(vec![playlist("Кино mix")]),
            query: "кино".into(),
            artist: Some(Arc::new(artist)),
            lyrics: LyricsState::Found(Arc::new(lyrics)),
            lyrics_line: Some(21),
            status: String::new(),
            ..playing()
        }
    }

    fn press(state: &mut State, keys: &[KeyCode]) {
        for key in keys {
            // Each by itself, whatever the one before was.
            state.key(KeyEvent::new(KeyCode::Null, KeyModifiers::NONE), Instant::now());
            state.key(KeyEvent::new(*key, KeyModifiers::NONE), Instant::now());
        }
    }

    /// Everything, on the page that shows.
    fn on(page: Section, view: Snapshot, language: &str) -> State {
        let mut state = State::new(I18n::new(language), true, page);
        state.hear(Arc::new(view), Instant::now(), time());
        assert_eq!(state.page(), page);
        state
    }

    const PAGES: [Section; 6] =
        [Section::Home, Section::UpNext, Section::Liked, Section::Artist, Section::Lyrics, Section::Results];

    #[test]
    fn home_in_80_by_24() {
        let screen = shown(&mut on(Section::Home, everything(), "en"), 80, 24);
        assert_eq!(screen[0], "g home   esc up next   f liked   w lyrics   / search   search results  ?  q quit");
        assert_eq!(
            screen[7..24],
            [
                "┌ home 1/7 ────────────────────────────────────────────────────────────────────┐",
                "│ ► Play my playlist                                                           │",
                "│ ── Your most played                                                          │",
                "│ ► Play all                                                                   │",
                "│   Группа крови                         ████████████████████████████      11  │",
                "│   Dynamite                             ████████                           3  │",
                "│ ── Moods and genres                                                          │",
                "│ ── Moods & moments                                                           │",
                "│   Chill                                                                      │",
                "│   Focus                                                                      │",
                "│ ── Genres                                                                    │",
                "│   Metal                                                                      │",
                "│ Any other genre: search for it and open Playlists.                           │",
                "│                                                                              │",
                "│                                                                              │",
                "└──────────────────────────────────────────────────────────────────────────────┘",
                "j k pick   enter play   ← → seek   ↑ ↓ volume                                   ",
            ]
        );
    }

    #[test]
    fn the_results_in_80_by_24() {
        let screen = shown(&mut on(Section::Results, everything(), "en"), 80, 24);
        assert_eq!(screen[0], "g home   esc up next   f liked   w lyrics   / search   search results  ?  q quit");
        assert_eq!(
            screen[7..24],
            [
                "┌ search results: кино 1/5 ────────────────────────────────────────────────────┐",
                "│ ── Songs                                                                     │",
                "│ ► Waka Waka (This Time for Africa)     Shakira                         3:45  │",
                "│   夜に駆ける                           YOASOBI                         4:21  │",
                "│ ── Artists                                                                   │",
                "│   Кино                                 1.2M monthly audience                 │",
                "│ ── Playlists                                                                 │",
                "│ ► Radio from all of them                                                     │",
                "│   Кино mix                             Drift • 10K views                     │",
                "│                                                                              │",
                "│                                                                              │",
                "│                                                                              │",
                "│                                                                              │",
                "│                                                                              │",
                "│                                                                              │",
                "└──────────────────────────────────────────────────────────────────────────────┘",
                "j k pick   enter play   ← → seek                                                ",
            ]
        );
    }

    #[test]
    fn an_artist_s_card_in_80_by_24() {
        let screen = shown(&mut on(Section::Artist, everything(), "ru"), 80, 24);
        assert_eq!(screen[0], "g главная   esc далее   f любимые   w текст   竹内まりやとそ…         ?  q выйти");
        assert_eq!(
            screen[7..24],
            [
                "┌ 竹内まりやとその仲間たち 1/5 ────────────────────────────────────────────────┐",
                "│ 1.2M monthly audience                                                        │",
                "│ ► Играть                                                                     │",
                "│   Добавить артиста в любимые                                                 │",
                "│ ── Популярные песни                                                          │",
                "│   Plastic Love                                                         4:58  │",
                "│ ── Альбомы и синглы                                                          │",
                "│   Variety                              1984                                  │",
                "│ ── Похожие артисты                                                           │",
                "│   杏里                                 300K monthly audience                 │",
                "│                                                                              │",
                "│                                                                              │",
                "│                                                                              │",
                "│                                                                              │",
                "│                                                                              │",
                "└──────────────────────────────────────────────────────────────────────────────┘",
                "j k выбор   enter включить   ← → перемотка   ↑ ↓ громкость                      ",
            ]
        );
    }

    #[test]
    fn the_lyrics_in_80_by_24() {
        let mut state = on(Section::Lyrics, everything(), "en");
        let screen = shown(&mut state, 80, 24);
        assert_eq!(
            screen[7..24],
            [
                "┌ lyrics 17/30 ────────────────────────────────────────────────────────────────┐",
                "│                                                                              │",
                "│   ♪                                                                          │",
                "│   A line of the song                                                         │",
                "│   A long line, which goes on for a good while and so takes more than one     │",
                "│   row                                                                        │",
                "│                                                                              │",
                "│   ♪                                                                          │",
                "│ ► A line of the song                                                         │",
                "│   A long line, which goes on for a good while and so takes more than one     │",
                "│   row                                                                        │",
                "│                                                                              │",
                "│   ♪                                                                          │",
                "│   A line of the song                                                         │",
                "│   A long line, which goes on for a good while and so takes more than one     │",
                "└──────────────────────────────────────────────────────────────────────────────┘",
                "j k pick   enter play   ← → seek   ↑ ↓ volume                                   ",
            ]
        );
        let buf = drawn(&mut state, 80, 24);
        assert_eq!(buf[(4, 15)].fg, Color::Reset, "the cursor's line is in one colour");
        press(&mut state, &[KeyCode::Char('j')]);
        let buf = drawn(&mut state, 80, 24);
        let sung = style_of(&buf, "► A line of the song");
        assert!(sung.fg == Some(Color::Cyan) && sung.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn the_help_in_80_by_24() {
        let mut state = on(Section::UpNext, everything(), "en");
        press(&mut state, &[KeyCode::Char('?')]);
        assert_eq!(
            shown(&mut state, 80, 24),
            [
                "g home   es┌ keyboard shortcuts ────────────────────────────────────┐  ?  q quit",
                "┌ from your│ Space      Play or pause                               │──────────┐",
                "│ ► Waka Wa│ N  P       Next or previous track                      │256 kbps  │",
                "│   Shakira│ X          Never play this track again                 │ ♥ liked  │",
                "│   ═══════│ Z          Undo a removal or “never play again”        │3 / 3:45  │",
                "│   m volum│ H          Remove this track from Liked                │          │",
                "└──────────│ C          Copy a link to this track                   │──────────┘",
                "┌ up next 1│ F          Liked songs and their radio                 │──────────┐",
                "│ ►     Wak│ W          This track's lyrics                         │    3:45  │",
                "│ 21:02 Гру│ A          This track's artist                         │ ♥  4:45  │",
                "│ 21:07 月 │ ← →        Seek 10 seconds    ↑ ↓  Volume              │    3:20  │",
                "│ 21:10 Caf│ M          Mute                                        │  100:00  │",
                "│ 22:50 Dyn│ R          Repeat this track                           │          │",
                "│          │ L          Stop leveling the loudness of tracks        │          │",
                "│          │ /  Ctrl+F  Search or change playlist                   │          │",
                "│          │ G          Home: your most played, moods and genres    │          │",
                "│          │ Enter      Search, or play the picked song             │          │",
                "│          │ J  K       Next or previous row                        │          │",
                "│          │ Esc        Close search results, go to Up next         │          │",
                "│          │ D          Hide the track from Discord                 │          │",
                "│          │ S          Premium quality: sign in through a browser  │          │",
                "│          │ ?          Show shortcuts     Q  Quit                  │          │",
                "└──────────└────────────────────────────────────────────────────────┘──────────┘",
                "j k pick   enter play   ← → seek   ↑ ↓ volume                                   ",
            ]
        );
        assert_eq!(state.scroll.help_most, 0);
    }

    #[test]
    fn the_help_in_russian() {
        let view = Snapshot { cookies: "Firefox".into(), volume: 0, repeat: true, liked: false, ..everything() };
        let mut state = on(Section::UpNext, view, "ru");
        press(&mut state, &[KeyCode::Char('?')]);
        assert_eq!(
            shown(&mut state, 80, 24),
            [
                "g главная ┌ сочетания клавиш ───────────────────────────────────────┐ ?  q выйти",
                "┌ из вашег│ Пробел     Играть или пауза                             │──────────┐",
                "│ ► Waka W│ N  P       Следующий или предыдущий трек                │256 kbps  │",
                "│   Shakir│ X          Больше не включать этот трек                 │нравится  │",
                "│   ══════│ Z          Вернуть убранный трек                        │3 / 3:45  │",
                "│   m без │ H          Добавить трек в любимые                      │          │",
                "└─────────│ C          Скопировать ссылку на этот трек              │──────────┘",
                "┌ далее 1/│ F          Любимые песни и радио по ним                 │──────────┐",
                "│ ►     Wa│ W          Текст этого трека                            │    3:45  │",
                "│       Гр│ A          Артист этого трека                           │ ♥  4:45  │",
                "│       月│ ← →        Перемотка на 10 секунд       ↑ ↓  Громкость  │    3:20  │",
                "│       Ca│ M          Включить звук                                │  100:00  │",
                "│       Dy│ R          Не повторять этот трек                       │          │",
                "│         │ L          Не выравнивать громкость треков              │          │",
                "│         │ /  Ctrl+F  Поиск или смена плейлиста                    │          │",
                "│         │ G          Главная: ваши песни, настроения и жанры      │          │",
                "│         │ Enter      Найти или включить выбранную песню           │          │",
                "│         │ J  K       Следующая или предыдущая строка              │          │",
                "│         │ Esc        Закрыть поиск, перейти в «Далее»             │          │",
                "│         │ D          Скрыть трек из Discord                       │          │",
                "│         │ S          Вход через Firefox (S — другой браузер)      │          │",
                "│         │ ?          Показать сочетания клавиш    Q  Выйти        │          │",
                "└─────────└─────────────────────────────────────────────────────────┘──────────┘",
                "j k выбор   enter включить   ← → перемотка   ↑ ↓ громкость                      ",
            ]
        );
    }

    #[test]
    fn the_help_scrolls_where_it_doesn_t_fit() {
        let mut state = on(Section::UpNext, everything(), "en");
        press(&mut state, &[KeyCode::Char('?')]);
        assert_eq!(
            shown(&mut state, 40, 10),
            [
                "┌ keyboard shortcuts   ↑ ↓ ────────────┐",
                "│ Space      Play or pause             │",
                "│ N  P       Next or previous track    │",
                "│ X          Never play this track     │",
                "│            again                     │",
                "│ Z          Undo a removal or “never  │",
                "│            play again”               │",
                "│ H          Remove this track from    │",
                "│            Liked                     │",
                "└──────────────────────────────────────┘",
            ]
        );
        press(&mut state, &[KeyCode::Down; 99]);
        let screen = shown(&mut state, 40, 10);
        assert!(screen[8].contains("Q          Quit"), "{screen:?}");
        press(&mut state, &[KeyCode::Up]);
        assert!(!shown(&mut state, 40, 10)[8].contains("Quit"));
        // Larger again, all of it shows.
        assert!(shown(&mut state, 80, 24)[1].contains("Space"));
    }

    #[test]
    fn a_wide_letter_never_covers_the_help_s_frame() {
        for shift in ["", "x"] {
            let title = format!("{shift}{}", "夜".repeat(60));
            let mut state = state(Snapshot { current: song("a", &title, &title, 1.0), ..playing() }, "en");
            press(&mut state, &[KeyCode::Char('?')]);
            let screen = shown(&mut state, 110, 30);
            let left = screen.iter().find_map(|line| line.find("┌ keyboard")).expect("the box");
            assert!(left > 0);
            let sides = drawn(&mut state, 110, 30);
            let x = (0..110).find(|x| sides[(*x, 3)].symbol() == "┌").expect("the corner");
            assert!((3..26).all(|y| sides[(x - 1, y)].symbol().cell_width() < 2), "{screen:?}");
        }
    }

    #[test]
    fn small_pages_have_no_frames_either() {
        assert_eq!(
            shown(&mut on(Section::Lyrics, everything(), "en"), 40, 10),
            [
                "► Waka Waka (This Time for…  1:23 / 3:45",
                "  m volume 80%   r repeat   l level     ",
                "  while and so takes more than one row  ",
                "                                        ",
                "  ♪                                     ",
                "► A line of the song                    ",
                "  A long line, which goes on for a good ",
                "  while and so takes more than one row  ",
                "                                        ",
                "j k pick   enter play   ← → seek        ",
            ]
        );
        assert_eq!(
            shown(&mut on(Section::Results, everything(), "en"), 40, 10),
            [
                "► Waka Waka (This Time for…  1:23 / 3:45",
                "  m volume 80%   r repeat   l level     ",
                "── Songs                                ",
                "► Waka Waka (This Time for Africa)  3:45",
                "  夜に駆ける                        4:21",
                "── Artists                              ",
                "  Кино                                  ",
                "── Playlists                            ",
                "► Radio from all of them                ",
                "j k pick   enter play   ← → seek        ",
            ]
        );
    }

    #[test]
    fn the_first_line_names_the_page_that_shows_and_drops_the_others_whole() {
        for page in PAGES {
            let mut state = on(page, everything(), "ru");
            for width in 0..=120 {
                let buf = drawn(&mut state, width, 24);
                let first = &text(&buf)[0];
                let open: String = (0..width)
                    .map(|x| &buf[(x, 0)])
                    .filter(|cell| cell.fg == Color::Cyan)
                    .map(|cell| cell.symbol())
                    .collect();
                let name = match page {
                    Section::Home => "g главная",
                    Section::UpNext => "esc далее",
                    Section::Liked => "f любимые",
                    Section::Lyrics => "w текст",
                    Section::Artist => "竹内まりやとそ…",
                    _ => "результаты поиска",
                };
                assert!(open == name || width < 31, "{page:?} at {width}: {first}");
                assert!(first.ends_with("?  q выйти") || width < 13, "{width}: {first}");
                let rest = first.trim_end_matches("?  q выйти").trim();
                let whole = [
                    "g главная",
                    "esc далее",
                    "f любимые",
                    "w текст",
                    "/ найти",
                    "результаты поиска",
                    "竹内まりやとそ…",
                    "",
                ];
                assert!(width < 13 || rest.split("   ").all(|item| whole.contains(&item.trim())), "{width}: {first}");
            }
        }
    }

    #[test]
    fn the_line_being_sung_is_in_the_middle_until_the_cursor_is_moved() {
        // Ten lines of the page are in sight.
        let mut state = on(Section::Lyrics, everything(), "en");
        let sing = |state: &mut State, line| {
            state.hear(
                Arc::new(Snapshot { lyrics_line: line, changed: changed::LYRICS_LINE, ..everything() }),
                Instant::now(),
                time(),
            );
            let buf = drawn(state, 40, 20);
            let picked: Vec<_> =
                (0..20).filter(|y| buf[(2, *y)].modifier.contains(Modifier::REVERSED)).map(|y| y - 8).collect();
            picked
        };
        assert_eq!(sing(&mut state, Some(21)), [5]);
        // One of three lines, all of which it is on.
        assert_eq!(sing(&mut state, Some(22)), [4, 5, 6]);
        // At either end the page goes no further.
        assert_eq!(sing(&mut state, None), [0]);
        assert_eq!(sing(&mut state, Some(1)), [1]);
        assert_eq!(sing(&mut state, Some(38)), [5, 6, 7]);
        // Moved, it scrolls only as far as it must.
        assert_eq!(sing(&mut state, Some(21)), [5]);
        press(&mut state, &[KeyCode::Char('j')]);
        assert_eq!(sing(&mut state, Some(21)), [6, 7, 8]);
        press(&mut state, &[KeyCode::Char('j')]);
        assert_eq!(sing(&mut state, Some(21)), [9]);
        press(&mut state, &[KeyCode::Char('k')]);
        assert_eq!(sing(&mut state, Some(30)), [5, 6, 7]);
    }

    #[test]
    fn a_row_higher_than_the_page_shows_its_beginning() {
        let long = Lyrics {
            lines: vec!["one".into(), "two ".repeat(200), "three".into()],
            starts: vec![0.0, 1.0, 2.0],
            ..Lyrics::default()
        };
        let view = Snapshot { lyrics: LyricsState::Found(Arc::new(long)), lyrics_line: Some(1), ..everything() };
        let mut state = on(Section::Lyrics, view, "en");
        for follows in [true, false] {
            let buf = drawn(&mut state, 40, 10);
            assert!(text(&buf)[2].starts_with("► two two"), "{follows}");
            assert_eq!(state.scroll.top, 1);
            assert_eq!(state.follows(), follows);
            press(&mut state, &[KeyCode::Char('k')]);
            drawn(&mut state, 40, 10);
            press(&mut state, &[KeyCode::Char('j')]);
        }
        press(&mut state, &[KeyCode::Char('j')]);
        assert!(shown(&mut state, 40, 10)[8].starts_with("  three"));
    }

    #[test]
    fn a_text_without_spaces_is_broken_between_letters() {
        assert_eq!(wrap("夜に駆ける夜に駆ける", 7, 9), ["夜に駆", "ける夜", "に駆け", "る"]);
        assert_eq!(wrap("a longer one", 3, 9), ["a", "lon", "ger", "one"]);
        assert_eq!(wrap("夜に", 1, 9), ["夜", "に"]);
        assert_eq!(wrap("夜に", 0, 9), ["夜", "に"]);
        assert_eq!(wrap(" ", 9, 9), [""; 0]);
    }

    #[test]
    fn the_field_takes_the_last_line_with_the_cursor_in_sight() {
        let view = Snapshot { status: "Searching…".into(), ..everything() };
        let mut state = on(Section::Results, view, "en");
        press(&mut state, &[KeyCode::Char('/')]);
        let last = |state: &mut State, width: u16| {
            let mut terminal = Terminal::new(TestBackend::new(width, 24)).expect("a terminal");
            terminal.draw(|frame| draw(frame, state)).expect("a drawing");
            let at = terminal.get_cursor_position().expect("a cursor");
            assert_eq!(at.y, 23);
            (text(terminal.backend().buffer())[23].trim_end().to_owned(), at.x)
        };
        state.paste("Кино 夜に駆ける");
        assert_eq!(last(&mut state, 60), (format!("/ Кино 夜に駆ける{}Searching…", " ".repeat(33)), 17));
        press(&mut state, &[KeyCode::Left, KeyCode::Left]);
        assert_eq!(last(&mut state, 60).1, 13);
        // Narrow, it moves sideways no further than it must.
        press(&mut state, &[KeyCode::End]);
        assert_eq!(last(&mut state, 12), ("/ に駆ける".into(), 10));
        press(&mut state, &[KeyCode::Left; 4]);
        assert_eq!(last(&mut state, 12), ("/ に駆ける".into(), 2));
        press(&mut state, &[KeyCode::Left]);
        assert_eq!(last(&mut state, 12), ("/ 夜に駆ける".into(), 2));
        press(&mut state, &[KeyCode::Home]);
        assert_eq!(last(&mut state, 12), ("/ Кино 夜に".into(), 2));
        press(&mut state, &[KeyCode::Right; 6]);
        assert_eq!(last(&mut state, 12), ("/ Кино 夜に".into(), 9));
        press(&mut state, &[KeyCode::Right]);
        assert_eq!(last(&mut state, 12), ("/ ино 夜に駆".into(), 10));
        // What is typed shows in one line too, and however long it is.
        state.paste(&"夜".repeat(2000));
        for width in 3..60 {
            for keys in [[KeyCode::Left; 9], [KeyCode::Right; 9], [KeyCode::Backspace; 9]] {
                press(&mut state, &keys);
                assert!(last(&mut state, width).1 < width);
            }
        }
        assert!(shown(&mut state, 20, 1)[0].starts_with("/ "));
    }

    #[test]
    fn the_copied_link_shows_whole_beside_what_is_said_of_it() {
        let shared = Track::new("dQw4w9WgXcQ", "Song", "Artist");
        let mut state = state(Snapshot { current: shared, ..playing() }, "ru");
        press(&mut state, &[KeyCode::Char('c')]);
        let mut last = |width| shown(&mut state, width, 24)[23].trim_end().to_owned();
        let link = "https://audio-drift.github.io/drift/?v=dQw4w9WgXcQ";
        assert_eq!(last(100), format!("Ссылка скопирована   {link}            Loading playlist…"));
        assert_eq!(last(72), format!("Ссылка скопирована   {link}"));
        assert_eq!(last(60), link);
    }

    #[test]
    fn it_draws_in_any_size() {
        // What is in a line depends on the width, and which lines there are on the height: so every width without the
        // frames, with them and with all there is, and every height at the widths around which a line changes.
        let told = |width: u16, height: u16| {
            matches!(height, 2 | 5 | 14 | 24) || matches!(width, 0..=6 | 49 | 50 | 71 | 72 | 80)
        };
        let sizes = (0..=100).flat_map(|width| (0..=30).map(move |height| (width, height)));
        let sizes: Vec<_> = sizes.filter(|(width, height)| told(*width, *height)).collect();
        let draws = |mut state: State| {
            for (width, height) in &sizes {
                let area = Rect::new(0, 0, *width, *height);
                // How far it is scrolled is kept while the size changes.
                let mut scroll = state.scroll;
                let cursor = draw_all(&mut Buffer::empty(area), area, &state, &mut scroll);
                state.scroll = scroll;
                assert!(cursor.is_none_or(|at| area.contains(at)), "{cursor:?} in {area}");
            }
        };

        let undo = Some(Undo { title: "夜に駆ける".into(), disliked: false });
        let view = Snapshot { undo, error: "Something 夜に駆ける went wrong ".repeat(9), ..everything() };
        for page in PAGES {
            let mut plain = on(page, view.clone(), "ru");
            plain.hear(Arc::new(Snapshot { changed: changed::UNDO, ..view.clone() }), Instant::now(), time());
            draws(plain);
        }
        // What lies over a page or under it is the same on each.
        let mut helped = on(Section::UpNext, everything(), "en");
        press(&mut helped, &[KeyCode::Char('?')]);
        draws(helped);
        let mut asked = on(Section::UpNext, everything(), "en");
        asked.paste(&"Кино 夜に駆ける ".repeat(9));
        draws(asked);
        let mut copied = state(Snapshot { current: Track::new("dQw4w9WgXcQ", "", ""), ..playing() }, "en");
        press(&mut copied, &[KeyCode::Char('c')]);
        draws(copied);
        draws(state(Snapshot::default(), "en"));
    }
}
