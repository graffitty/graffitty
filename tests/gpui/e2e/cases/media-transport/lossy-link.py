"""A moving page keeps moving in a remote window while its video loses packets,
and through a narrow, slow link.

GPUI only: it has no shared scenario. The app drops or delays the packets it
receives; a real network is not covered."""
from _link import SETUP, keeps_moving, opened  # noqa: F401

LINKS = {"loses 5% of its packets": {"GRAFFITTY_TEST_DATAGRAM_LOSS": "5"},
         "loses 20% of its packets": {"GRAFFITTY_TEST_DATAGRAM_LOSS": "20"},
         "carries 10 Mbit/s, 50 ms late": {"GRAFFITTY_TEST_DATAGRAM_RATE": "1250000", "GRAFFITTY_TEST_DATAGRAM_DELAY": "50"}}


def play(t):
    page = opened(t)
    for index, (label, link) in enumerate(LINKS.items()):
        t.say(f"A window over a link that {label}")
        keeps_moving(t, page, f"link-{index}", link)
