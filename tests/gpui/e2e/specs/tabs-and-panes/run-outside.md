# Start a pane outside Main View without touching the others

1. A program in the only terminal writes down every size it is given.
2. Run `gft pane run --at X,Y --size 640x400` with a position outside Main View.
3. The first terminal keeps its place and gets no resize, not even a short one. A resize that is undone at once cuts off its text.
4. The new program sees its final size from the start.
