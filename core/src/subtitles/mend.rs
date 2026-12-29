//! Sets right what damaged files say about their times, as players do when they show them.

use super::time::Time;
use super::{Cue, Lost, Subtitles};

/// Marks an end that the file does not tell.
pub const NO_END: Time = Time::MIN;

pub fn mend(subtitles: &mut Subtitles, lost: &mut Lost) {
    let cues = &mut subtitles.cues;
    cues.iter_mut().for_each(Cue::trim);
    cues.retain(|cue| !cue.is_empty());
    for cue in cues.iter_mut() {
        cue.begin = cue.begin.max(0);
    }
    cues.sort_by_key(|cue| cue.begin);
    let mut wrong = 0;
    for at in 0..cues.len() {
        if cues[at].end > cues[at].begin {
            continue;
        }
        wrong += usize::from(cues[at].end != NO_END);
        let next = cues[at + 1..].iter().map(|cue| cue.begin).find(|&begin| begin > cues[at].begin);
        let cue = &mut cues[at];
        cue.end = cue.begin + reading_time(&cue.text());
        cue.end = next.map_or(cue.end, |next| cue.end.min(next));
    }
    match wrong {
        0 => {}
        1 => lost.add("1 subtitle that ended before it began got a new end"),
        many => lost.add(format!("{many} subtitles that ended before they began got new ends")),
    }
}

/// About as long as people need for it.
fn reading_time(text: &str) -> Time {
    const EACH: Time = 70;
    (text.chars().count() as Time * EACH).clamp(1500, 7000)
}

/// Captions that were made while somebody spoke repeat the line before under every new one. Each line stays once, from when
/// it came.
pub fn unroll(cues: &mut Vec<Cue>) -> bool {
    const FEWEST: usize = 5;
    let lines = |cue: &Cue| -> Vec<String> {
        cue.text().lines().map(|line| line.trim().to_owned()).filter(|line| !line.is_empty()).collect()
    };
    let shown: Vec<_> = cues.iter().map(lines).collect();
    let repeats = |at: usize| match (&shown[at - 1][..], &shown[at][..]) {
        ([.., last], [first, ..]) => last == first,
        _ => false,
    };
    let count = (1..cues.len()).filter(|&at| repeats(at)).count();
    // A single word again and again is no line that rolls.
    let rolls = (1..cues.len()).filter(|&at| repeats(at) && shown[at].len() > 1).count();
    if cues.len() < FEWEST || count * 10 < (cues.len() - 1) * 6 || rolls * 3 < count {
        return false;
    }
    let mut kept: Vec<Cue> = Vec::new();
    for (at, cue) in cues.drain(..).enumerate() {
        let known = if at > 0 && repeats(at) { 1 } else { 0 };
        let mut all = cue.lines();
        all.retain(|line| line.iter().any(|span| !span.text.trim().is_empty()));
        let mut fresh = Cue { spans: Vec::new(), place: Default::default(), ..cue };
        for (number, line) in all.into_iter().skip(known).enumerate() {
            if number > 0 {
                fresh.push("\n", Default::default(), None);
            }
            fresh.spans.extend(line);
        }
        if !fresh.is_empty() {
            kept.push(fresh);
        } else if let Some(last) = kept.last_mut().filter(|last| last.end + 100 >= fresh.begin) {
            last.end = last.end.max(fresh.end);
        }
    }
    *cues = kept;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cue(begin: Time, end: Time, text: &str) -> Cue {
        let mut cue = Cue { begin, end, ..Cue::default() };
        cue.push(text, Default::default(), None);
        cue
    }

    #[test]
    fn a_wrong_end_becomes_one_that_can_be_read() {
        let cues = vec![
            cue(5000, 1000, "back"),
            cue(-20, 900, "early"),
            cue(6000, 6000, "a"),
            cue(6500, NO_END, "b"),
            cue(7000, 8000, " \n"),
        ];
        let (mut subtitles, mut lost) = (Subtitles { cues, rate: None }, Lost::default());
        mend(&mut subtitles, &mut lost);
        let times: Vec<_> = subtitles.cues.iter().map(|cue| (cue.begin, cue.end)).collect();
        assert_eq!(times, [(0, 900), (5000, 6000), (6000, 6500), (6500, 8000)]);
        assert_eq!(lost.0, ["2 subtitles that ended before they began got new ends"]);
    }

    #[test]
    fn lines_that_roll_up_stand_once() {
        let mut cues = vec![
            cue(0, 2000, " \none two"),
            cue(2000, 2010, "one two\n "),
            cue(2010, 4000, "one two\nthree"),
            cue(4000, 4010, "three\n "),
            cue(4010, 6000, "three\nfour five"),
            cue(6000, 6010, "four five\n "),
        ];
        assert!(unroll(&mut cues));
        let left: Vec<_> = cues.iter().map(|cue| (cue.begin, cue.end, cue.text())).collect();
        assert_eq!(left, [(0, 2010, "one two".into()), (2010, 4010, "three".into()), (4010, 6010, "four five".into())]);
        let mut cues: Vec<_> = (0..9).map(|at| cue(at * 1000, at * 1000 + 900, if at % 2 == 0 { "no" } else { "yes" })).collect();
        assert!(!unroll(&mut cues));
    }
}
