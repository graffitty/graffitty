import XCTest

/// `simctl` cannot turn a simulator; a UI test can.
final class Rotate: XCTestCase {
    func testSideways() {
        XCUIDevice.shared.orientation = .landscapeLeft
        XCTAssertEqual(XCUIDevice.shared.orientation, .landscapeLeft)
    }
}
