# The menu bar mark

`videorc-mark.svg` is Videorc's logo for the Mac menu bar: one colour, 18
points high. The full logo (`apps/desktop/build-resources/icon.icns`) is a
grey smudge at that size, so this is its recognisable part, traced from the
1024 px artwork: the head with its two ears, the slanted eye on the left, the
round machine eye on the right, and the two big tusks at the ends of the
scowl. The eyes and tusks are holes, a little larger than in the artwork, so
that they survive on a display without Retina.

The Mac app reads this file (`crates/videorc-app-core/src/desktop/menu_bar_picture.rs`),
which only knows the absolute path commands `M`, `L`, `C` and `Z`. The red
marks for recording and on air are drawn beside it, never over it.
