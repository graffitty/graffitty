# Terminal scrollbar interactions

Run in Flat 2D, including with touch controls enabled. Create enough shell
output to fill several pages of history, then start halfway through it.

1. Drag the thumb upward and downward. The terminal history must follow it.
2. Click empty track above the thumb, then below it. Each click pages in the
   requested direction.
3. Press and hold empty track above and below the thumb. After a short initial
   delay, paging repeats until the thumb reaches the pointer.
4. Move outside the scrollbar and release. Scrolling must stop and stay stopped.
5. Scroll with the wheel, then with the trackpad, while the pointer is on the
   scrollbar. The history moves as it does beside the bar.
6. The world must retain its pan and zoom. No scrollbar press may reach terminal
   text-selection input. An unexpected message fails the case.

The case uses the mouse and a real terminal's history, and holds the button in real time.
