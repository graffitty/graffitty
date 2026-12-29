//! Which terminals close together: a terminal takes along every terminal it
//! started, and theirs, unless one was started to outlive its parent.
use std::collections::BTreeSet;

/// `roots` and every terminal that closes with them. `links` holds
/// `(child, parent)` for each child that ends with its parent.
pub fn closing_with(roots: impl IntoIterator<Item = u64>, links: &[(u64, u64)]) -> BTreeSet<u64> {
    let mut closing = BTreeSet::new();
    let mut next: Vec<u64> = roots.into_iter().collect();
    while let Some(id) = next.pop() {
        if closing.insert(id) {
            next.extend(links.iter().filter(|(_, parent)| *parent == id).map(|(child, _)| *child));
        }
    }
    closing
}

#[cfg(test)]
mod tests {
    use super::closing_with;

    #[test]
    fn a_terminal_takes_its_children_and_theirs() {
        let links = [(2, 1), (3, 1), (4, 3), (6, 5)];
        assert_eq!(closing_with([1], &links), [1, 2, 3, 4].into());
        assert_eq!(closing_with([3], &links), [3, 4].into());
        assert_eq!(closing_with([2, 5], &links), [2, 5, 6].into());
        assert_eq!(closing_with([1], &[(2, 1), (1, 2)]), [1, 2].into(), "a loop ends");
    }
}
