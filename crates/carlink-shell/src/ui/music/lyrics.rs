//! The words of the song on the ground of the player. The line that is sung stands large
//! at one height, and the others go by. The words are kept only while this page is open.

use super::*;

/// The line that is sung, and the others.
pub(super) const NOW: f32 = HERO;
pub(super) const OTHER: f32 = 44.0;
/// Its middle, from it to the lines beside it, and from one of those to the next.
const NOW_CY: f32 = 426.0;
const BESIDE: f32 = 124.0;
const PITCH: f32 = 90.0;
/// From a line to its second row.
const ROW_PITCH: [f32; 2] = [66.0, 48.0];
/// Lines are seen between these two heights.
const SEEN: [f32; 2] = [180.0, 770.0];
/// A new line comes from this far below, and fades in from this much.
const COMES_FROM: f32 = 48.0;
const FADES_FROM: f32 = 0.35;
const LINE_MS: f32 = 200.0;
/// Who gave the words.
const PROVIDER_CY: f32 = 832.0;
/// Free at both sides of a line.
const SIDES: f32 = 40.0;

/// A line on the screen: which one, the middles of its rows.
#[derive(Debug, Clone, PartialEq)]
struct Lying {
    line: usize,
    cy: Vec<f32>,
}

/// Where the lines stand around the one of `now`; before the first one the place in the
/// middle is empty. `rows` tells how many rows a line has.
fn lying(count: usize, now: Option<usize>, rows: impl Fn(usize) -> usize) -> Vec<Lying> {
    let mut all = Vec::new();
    let (mut above, mut below) = (NOW_CY, NOW_CY);
    if let Some(line) = now {
        let more = rows(line).saturating_sub(1) as f32 * ROW_PITCH[0];
        let first = NOW_CY - more / 2.0;
        let cy = (0..rows(line)).map(|n| first + ROW_PITCH[0] * n as f32);
        all.push(Lying {
            line,
            cy: cy.collect(),
        });
        (above, below) = (first, first + more);
    }
    let mut last = below + BESIDE;
    for line in now.map_or(0, |now| now + 1)..count {
        if last > SEEN[1] {
            break;
        }
        let cy: Vec<f32> = (0..rows(line))
            .map(|n| last + ROW_PITCH[1] * n as f32)
            .collect();
        last = cy.last().copied().unwrap_or(last) + PITCH;
        all.push(Lying { line, cy });
    }
    let mut last = above - BESIDE;
    for line in (0..now.unwrap_or(0)).rev() {
        if last < SEEN[0] {
            break;
        }
        let first = last - ROW_PITCH[1] * rows(line).saturating_sub(1) as f32;
        let cy = (0..rows(line)).map(|n| first + ROW_PITCH[1] * n as f32);
        all.push(Lying {
            line,
            cy: cy.collect(),
        });
        last = first - PITCH;
    }
    all
}

impl ShellApp {
    /// Asks for the words of the song that plays.
    pub(super) fn ask_lyrics(&mut self, now_ms: u64) {
        let Some(uri) = song_of(self) else { return };
        self.music.words = Some((uri.clone(), now_ms));
        self.state.lyrics_again = Again::default();
        let request_id = self.request_id();
        let command = MusicCommand::Lyrics { request_id, uri };
        self.send(ShellCommand::Music(command));
    }

    pub(super) fn draw_lyrics(
        &mut self,
        pen: &Pen<'_>,
        l: &Layout,
        a: &mut Vec<UiAction>,
        now_ms: u64,
    ) {
        self.draw_page_bar(pen, Some("Lyrics"), a, now_ms);
        let song = song_of(self);
        let asked = self.music.words.as_ref().map(|(uri, _)| uri);
        if song.is_some() && asked != song.as_ref() {
            // Those of the song before are not those of this one.
            self.music.line = Cross::default();
            if let Some(at) = self.music.scroll() {
                *at = Scroll::default();
            }
            self.ask_lyrics(now_ms);
        } else if let Some(due) = self.state.lyrics_again.watch(pen.ui.ctx(), now_ms) {
            let (why, again) = (self.state.lyrics.take(), self.state.lyrics_again.clone());
            self.ask_lyrics(now_ms);
            self.state.lyrics_again = again;
            // After a pause it says what is wrong until there is an answer.
            self.state.lyrics = why.filter(|_| due == Due::Pause);
        }
        let (left, right) = (frame::LEFT, rows::right(&pen.g));
        let say = |sentence: &str, button: Option<&str>| {
            let (middle, wide) = ((left + right) / 2.0, right - left);
            let (align, ink) = (Align2::CENTER_CENTER, pen.p.text);
            pen.text(middle, 400.0, align, sentence, OTHER, ink, wide);
            let r = around(middle, 520.0, 320.0, MAIN_TOUCH);
            button.is_some_and(|word| pen.button(r, word, None, Look::Primary, true))
        };
        let words = self.state.lyrics.clone();
        let again = match &words {
            Some(Ok(words)) if words.lines.iter().any(|l| !l.text.trim().is_empty()) => {
                match words.timed {
                    true => self.draw_sung(pen, a, words),
                    false => self.draw_text(pen, l, words),
                }
                if let Some(by) = &words.provider {
                    let (cx, middle) = ((left + right) / 2.0, Align2::CENTER_CENTER);
                    let (by, ink) = (format!("Lyrics from {by}"), pen.p.text_dim);
                    pen.text(cx, PROVIDER_CY, middle, &by, SMALL_TEXT, ink, right - left);
                }
                false
            }
            Some(Ok(_) | Err(ServiceError::NotFound(_))) => {
                say("There are no words for this song", None)
            }
            Some(Err(why)) => say(&crate::words::reason(why), Some("Try again")),
            None => {
                let since = self.music.words.as_ref().map_or(now_ms, |(_, at)| *at);
                match Wait::follow(pen.ui.ctx(), now_ms.saturating_sub(since)) {
                    Wait::Nothing => false,
                    Wait::Shapes => {
                        let cx = (left + right) / 2.0;
                        let bar = |n: u8| around(cx, 302.0 + 124.0 * f32::from(n), 620.0, 40.0);
                        rows::shapes(pen, (0..3).map(bar), 20.0);
                        false
                    }
                    Wait::Words => say("Waiting for the words", None),
                    Wait::Button => say("Spotify has not answered yet", Some("Try again")),
                }
            }
        };
        if again {
            self.ask_lyrics(now_ms);
        }
    }

    /// Words with times: they go with the song, and a tap on a line goes there.
    fn draw_sung(&mut self, pen: &Pen<'_>, a: &mut Vec<UiAction>, words: &Lyrics) {
        let position = self.state.now_position_ms(crate::app::unix_ms());
        let position = position.unwrap_or(0);
        // Lines without words are rests: nothing is sung then.
        let lines: Vec<(u64, &str)> = words
            .lines
            .iter()
            .filter(|line| !line.text.trim().is_empty())
            .map(|line| (line.at_ms.unwrap_or(0), line.text.trim()))
            .collect();
        let sung = words.line_at(position).map(|at| &words.lines[at]);
        let now = lines.iter().rposition(|(at, _)| *at <= position);
        let rest = sung.is_none_or(|line| line.text.trim().is_empty());
        if self.song().is_some_and(|t| t.playing) {
            // The next line comes on its time, whatever else is drawn.
            let next = words.lines.iter().filter_map(|line| line.at_ms);
            if let Some(next) = next.filter(|at| *at > position).min() {
                let wait = Duration::from_millis((next - position).clamp(1, 5_000));
                pen.ui.ctx().request_repaint_after(wait);
            }
        }
        let (left, right) = (frame::LEFT + SIDES, rows::right(&pen.g) - SIDES);
        let (cx, room) = ((left + right) / 2.0, right - left);
        let split = |line: usize, size: f32| {
            let whole = lines[line]
                .1
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let (first, rest) = rows::two_lines(pen, &whole, size, room);
            let rest = Some(rest.to_owned()).filter(|rest| !rest.is_empty());
            [Some(first.to_owned()), rest]
        };
        let size = |line| if Some(line) == now { NOW } else { OTHER };
        let rows_of = |line| split(line, size(line)).iter().flatten().count();
        let places = lying(lines.len(), now, rows_of);
        let line = &mut self.music.line;
        let (_, _, share) = line.show(now.map_or(0, |n| n + 1), LINE_MS, &mut self.motion);
        let mark = motion::mark(pen.ui);
        for place in &places {
            let high = PITCH + ROW_PITCH[1] * (place.cy.len() - 1) as f32;
            let first = place.cy[0];
            let middle = (first + place.cy[place.cy.len() - 1]) / 2.0;
            let on = Some(place.line) == now;
            let hit = around(cx, middle, room, high);
            let response = pen.hit(hit, ("line", place.line));
            pen.press_on(hit, 24.0, &response, pen.p.background);
            // Not fainter: on the ground of a cover that is the least one can read.
            let sung = on && !rest;
            let colour = if sung { pen.p.text } else { pen.p.text_dim };
            let size = size(place.line);
            let texts = split(place.line, size);
            for (text, cy) in texts.iter().flatten().zip(&place.cy) {
                pen.bold(cx, *cy, Align2::CENTER_CENTER, text, size, colour, room);
            }
            if response.clicked() {
                let seconds = lines[place.line].0 as f64 / 1_000.0;
                a.push(send(MusicCommand::Seek {
                    to: SeekTo::Absolute { seconds },
                }));
            }
        }
        if share < 1.0 {
            let down = vec2(0.0, pen.g.px(COMES_FROM * (1.0 - share)));
            let seen = FADES_FROM + (1.0 - FADES_FROM) * share;
            motion::shift(pen.ui, mark, down, seen);
        }
    }

    /// Words without times: a list to move by hand.
    fn draw_text(&mut self, pen: &Pen<'_>, l: &Layout, words: &Lyrics) {
        let right = rows::right(&pen.g) - lists::ARROW_HIT;
        let list = area(
            frame::LEFT,
            LIST_TOP,
            right - frame::LEFT,
            PROVIDER_CY - 40.0 - LIST_TOP,
        );
        let room = list.width() - SIDES * 2.0;
        let mut lines: Vec<String> = Vec::new();
        for line in &words.lines {
            let whole = line.text.split_whitespace().collect::<Vec<_>>().join(" ");
            let (first, rest) = rows::two_lines(pen, &whole, OTHER, room);
            lines.push(first.to_owned());
            if !rest.is_empty() {
                lines.push(rest.to_owned());
            }
        }
        let pitch = 66.0;
        let most = pitch * lines.len() as f32 - list.height();
        let reach = self.move_songs(pen, l, list, most);
        let y = self.music.scroll().map_or(0.0, |s| s.y);
        let ink = &pen.clipped(reach.clip.with_max_y(list.bottom()));
        for (n, line) in lines.iter().enumerate() {
            let cy = list.top() + pitch * (n as f32 + 0.5) - y;
            if cy > list.top() - pitch && cy < list.bottom() + pitch {
                let (cx, middle) = (list.center().x, Align2::CENTER_CENTER);
                ink.bold(cx, cy, middle, line, OTHER, pen.p.text, room);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lines_stand_around_the_one_that_is_sung() {
        let rows = |line| if line == 6 { 2 } else { 1 };
        let mut all = lying(9, Some(4), rows);
        all.sort_by_key(|l| l.line);
        let cy: Vec<(usize, Vec<f32>)> = all.into_iter().map(|l| (l.line, l.cy)).collect();
        assert_eq!(
            cy,
            [
                (2, vec![212.0]),
                (3, vec![302.0]),
                (4, vec![426.0]),
                (5, vec![550.0]),
                (6, vec![640.0, 688.0]),
            ]
        );
    }

    #[test]
    fn before_the_first_line_the_middle_is_free() {
        let all = lying(3, None, |_| 1);
        assert_eq!(all[0].cy, [550.0]);
        assert!(all.iter().all(|l| l.cy[0] > NOW_CY));
        assert!(lying(0, None, |_| 1).is_empty());
        // A long line takes its room on both sides.
        let all = lying(3, Some(1), |line| if line == 1 { 2 } else { 1 });
        assert_eq!(all[0].cy, [393.0, 459.0]);
        assert_eq!((all[1].cy[0], all[2].cy[0]), (583.0, 269.0));
    }
}
