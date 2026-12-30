# Zooming keeps memory bounded

A fallback font, such as the one for Korean, has its own letters for every size of a zoom.

1. Fill a terminal with several hundred different Korean letters.
2. Zoom in and out nine times, a different distance each time.
3. After the third round, the app's memory grows by less than 100 MB in six more rounds.
4. The terminal still shows its text and accepts typing.
