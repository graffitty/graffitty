//! Windows uses UINT_MAX for a page. Keep the notch fraction for the viewport.
pub(crate) fn distance(notches: f32, setting: u32) -> (f32, bool) {
    if setting == u32::MAX {
        (notches, true)
    } else {
        (notches * setting as f32, false)
    }
}

#[test]
fn page_is_not_a_line_count() {
    assert_eq!(distance(1., 0), (0., false));
    assert_eq!(distance(-2., 3), (-6., false));
    assert_eq!(distance(0.5, u32::MAX), (0.5, true));
}
