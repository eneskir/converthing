//! In which order the things on a slide are read.

/// Where something stands: its left, top, right and bottom side.
pub type Area = [f64; 4];

/// The order as somebody reads who looks at them. The file has them in the order in which they were made, which is right
/// for most of them, so of the two ways to read a page the one is taken that is nearer to it.
pub fn read(areas: &[Option<Area>]) -> Vec<usize> {
    /// Nobody reads a slide with more than this in it.
    const MOST: usize = 500;
    let made: Vec<usize> = (0..areas.len()).collect();
    let known: Vec<Area> = areas.iter().flatten().copied().collect();
    if known.len() < areas.len() || areas.len() > MOST {
        return made;
    }
    let (by_columns, by_rows) = (cut(&known, made.clone(), 0), cut(&known, made, 1));
    if jumps(&by_rows) < jumps(&by_columns) { by_rows } else { by_columns }
}

/// How often the next one is not that which was made next.
fn jumps(order: &[usize]) -> usize {
    order.windows(2).filter(|pair| pair[1] != pair[0] + 1).count()
}

/// Parts the things where nothing stands between them, first beside each other (0) or below each other (1), then the
/// other way.
fn cut(areas: &[Area], those: Vec<usize>, side: usize) -> Vec<usize> {
    if those.len() < 2 {
        return those;
    }
    for side in [side, 1 - side] {
        let groups = apart(areas, &those, side);
        if groups.len() > 1 {
            return groups.into_iter().flat_map(|group| cut(areas, group, 1 - side)).collect();
        }
    }
    those
}

fn apart(areas: &[Area], those: &[usize], side: usize) -> Vec<Vec<usize>> {
    /// Boxes have room around their words, so their edges may lie over each other a little.
    const LOOSE: f64 = 0.1;
    let span = |at: usize| {
        let (from, to) = (areas[at][side], areas[at][side + 2]);
        let loose = (to - from) * LOOSE;
        (from + loose, to - loose)
    };
    let mut sorted = those.to_vec();
    sorted.sort_by(|&one, &other| span(one).0.total_cmp(&span(other).0));
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut end = f64::NEG_INFINITY;
    for at in sorted {
        let (from, to) = span(at);
        match groups.last_mut().filter(|_| from < end) {
            Some(group) => group.push(at),
            None => groups.push(vec![at]),
        }
        end = end.max(to);
    }
    groups.iter_mut().for_each(|group| group.sort_unstable());
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(areas: &[Area]) -> Vec<usize> {
        read(&areas.iter().copied().map(Some).collect::<Vec<_>>())
    }

    #[test]
    fn columns_are_read_one_after_the_other() {
        // Two headings, then the text below each.
        let areas = [[0., 0., 40., 10.], [50., 0., 90., 10.], [0., 12., 40., 80.], [50., 12., 90., 80.]];
        assert_eq!(order(&areas), [0, 1, 2, 3]);
        // The same, made column by column, and the last one first.
        assert_eq!(order(&[areas[1], areas[3], areas[0], areas[2]]), [2, 3, 0, 1]);
    }

    #[test]
    fn what_was_made_late_is_read_where_it_stands() {
        let areas = [[0., 40., 90., 60.], [0., 70., 90., 90.], [0., 0., 90., 20.]];
        assert_eq!(order(&areas), [2, 0, 1]);
    }

    #[test]
    fn what_lies_on_each_other_or_nowhere_stays_as_it_was_made() {
        assert_eq!(order(&[[0., 0., 90., 90.], [10., 50., 40., 60.], [10., 10., 40., 20.]]), [0, 1, 2]);
        assert_eq!(read(&[Some([0., 50., 9., 60.]), None, Some([0., 0., 9., 9.])]), [0, 1, 2]);
    }
}
