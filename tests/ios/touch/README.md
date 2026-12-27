# iOS touch check

Run this before every TestFlight upload. It taps, drags, long-presses and pinches the app in an iPad simulator, and fails if the app closes.

1. Run `mise run gpui:ios:build`.
2. Boot an iPad simulator and run `xcrun simctl install booted build/gpui-mobile/ios-simulator.noindex/Graffitty.app`.
3. Copy this folder outside the repository, then run `xcodegen` in the copy.
4. Run `xcodebuild test -project GraffittyTouch.xcodeproj -scheme TouchTests -destination "id=<simulator>"`.

It uses simulated touches on the connection page. It is not a physical-device pass.
