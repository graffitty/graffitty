# Zoom out smoothly when a rule ends typing effects

1. In Flat 2D with adaptive zoom, add a rule that settles typing effects in
   `cat`. Place two floating terminals apart, run `cat` in one and zoom out.
2. Type in the other until the view zooms in, then press Ctrl+D.
3. Focus moves to `cat` and typing zoom ends. The camera pans there and zooms
   out over several frames to the zoom from before typing. It never cuts.
