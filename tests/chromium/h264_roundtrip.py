"""Check WebCodecs against the running CEF renderer over its existing CDP session."""

import base64
import json
from pathlib import Path


def verify_h264(call, session):
    fixture = Path(__file__).with_name("fixtures") / "red-h264.mp4"
    media_url = "data:video/mp4;base64," + base64.b64encode(fixture.read_bytes()).decode("ascii")
    probe = Path(__file__).with_suffix(".js").read_text()
    result = call("Runtime.evaluate", {
        "expression": f"({probe})({json.dumps(media_url)})",
        "awaitPromise": True,
        "returnByValue": True,
    }, session)
    assert "exceptionDetails" not in result, result
    evidence = result["result"]["value"]
    assert evidence["playedRed"] and evidence["decodedRed"] and evidence["encodedBytes"] > 0, evidence
    return evidence
