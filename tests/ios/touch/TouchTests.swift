import XCTest

/// The installed app survives fingers. Build 49 (0.0.20) aborted on its first touch.
final class TouchTests: XCTestCase {
    func testAppSurvivesTouches() {
        let app = XCUIApplication(bundleIdentifier: "com.graffitty.client")
        app.launch()
        XCTAssertTrue(app.wait(for: .runningForeground, timeout: 20))
        sleep(3)
        let at = { (x: Double, y: Double) in app.coordinate(withNormalizedOffset: CGVector(dx: x, dy: y)) }
        at(0.5, 0.5).tap()
        sleep(1)
        XCTAssertEqual(app.state, .runningForeground, "A tap")
        at(0.5, 0.7).press(forDuration: 0.1, thenDragTo: at(0.5, 0.3))
        sleep(1)
        XCTAssertEqual(app.state, .runningForeground, "A drag")
        at(0.3, 0.3).press(forDuration: 1)
        sleep(1)
        XCTAssertEqual(app.state, .runningForeground, "A long press")
        app.pinch(withScale: 1.5, velocity: 1)
        sleep(1)
        XCTAssertEqual(app.state, .runningForeground, "A pinch")
        let shot = XCTAttachment(screenshot: app.screenshot())
        shot.lifetime = .keepAlways
        add(shot)
    }
}
