use super::*;

#[test]
fn nested_records_keep_real_parents_and_terminal_values() {
    let mut capture = Capture::new();
    capture.point("main", true, [10, 20]);
    capture.point("kernel.new", true, [12, 21]);
    capture.point("kernel.new", false, [30, 24]);
    capture.point("main", false, [40, 25]);
    assert_eq!(capture.render(), Err(Error::Busy));
    capture.sealed = true;
    capture.status = "complete";
    let text = capture.render().unwrap();
    assert!(text.contains("span 1 0 main 10 20 40 25\n"));
    assert!(text.contains("span 2 1 kernel.new 12 21 30 24\n"));
}

#[test]
fn overflow_bad_nesting_and_clock_regression_are_explicit() {
    let mut capture = Capture::new();
    for _ in 0..DEPTH {
        capture.point("nested", true, [10, 20]);
    }
    capture.point("nested", true, [10, 20]);
    assert_eq!(capture.status, "capacity");
    let mut capture = Capture::new();
    capture.point("parent", true, [10, 20]);
    capture.point("other", false, [11, 21]);
    assert_eq!(capture.status, "nesting");
    let mut capture = Capture::new();
    capture.point("parent", true, [10, 20]);
    capture.point("parent", false, [9, 21]);
    assert_eq!(capture.status, "clock");
}

#[test]
fn label_and_span_limits_fail_without_overwriting_earlier_records() {
    let mut capture = Capture::new();
    for _ in 0..SPANS {
        capture.point("one", true, [10, 20]);
        capture.point("one", false, [11, 21]);
    }
    capture.point("overflow", true, [12, 22]);
    assert_eq!(capture.status, "capacity");
    assert_eq!(capture.spans[0].end, Some([11, 21]));
    let mut capture = Capture::new();
    capture.point(&"x".repeat(LABEL + 1), true, [10, 20]);
    assert_eq!(capture.status, "label");
}
