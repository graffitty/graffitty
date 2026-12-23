# graffitty.nvim README video

Re-creates the scenes of tmux-send.nvim's original demo in Graffitty, using
graffitty.nvim's README mappings and real keyboard and mouse input:

1. Neovim → IPython: send a line, a `def` block, a call and selections.
2. Neovim → bash: run a line and a loop from a shell script.
3. Neovim → Neovim: copy code into another Neovim; bracketed paste keeps indentation.
4. nvim-tree, neo-tree, oil, fyler → zsh (shown with Fyler): send directory paths (zsh `AUTO_CD` enters them), open a file with
   `vi`, then build a `vimdiff` command from two paths sent without Enter (`2_`).
5. Tabs: from tab 1, `23-` runs the script in tab 2, pane 3.

Panes are named with Rename Pane after the README's `.N` pane numbers, so each
header shows the count that reaches it. The video shows each `2-`, `2_` and `23-`
with the main demo's keycaps (`../main-demo/composition/keycaps`).

In the tabs scene, `.1` and `.2` share the top row and `.3` has the row below:
pane numbers go left to right, row by row.

## Record

```sh
python3 tests/gpui/e2e/build.py   # Once, and after changing the app
uv run videos/graffitty-nvim/recording/record.py --output build/graffitty-nvim-demo/takes/NAME
```

Nothing opens on screen. Needs a Mac with Neovim, uv, Git and FFmpeg with
libsvtav1. `--scene ipython|bash|neovim|fyler|tabs` rehearses one scene.

- The app, server and shells are private. The demo project is created at
  `/Users/Shared/gft/demo` and removed afterwards. The recorder refuses to run
  if `/Users/Shared/gft` exists.
- The first run downloads the plugins, IPython and zsh highlighting into
  `build/graffitty-nvim-demo/`, all at pinned versions except tokyonight,
  web-devicons and lazy.nvim.
- Film while the Mac is otherwise idle. `repeated_frames` in `capture.json`
  counts pictures that came too late; near zero is smooth.

<details><summary>How the film keeps natural speed</summary>

`videos/shared/gpui_take.py` drives the app with the end-to-end test harness.
Input and the app's animation clock run three times slower while filming, and
the video plays both at 1×. Shell programs run at real speed, so only their
output can appear sooner than in life.

</details>

## Render

Render your take, or restore the saved ones first. The title font comes from
the main demo's assets:

```sh
dvc pull videos/main-demo/assets.dvc
dvc pull videos/graffitty-nvim/assets.dvc
python3 videos/graffitty-nvim/composition/render.py videos/graffitty-nvim/assets/takes/NAME
```

Writes `videos/artifacts/graffitty-nvim/graffitty-nvim-demo.webm`, an H.264 MP4
for GitHub uploads, a 960-pixel GIF and a JSON report. Titles use the main demo's
Open Sans style. The window is larger than in the main demo and the terminal font
is 18, so code stays readable at README size.

The takes keep the terminal sheet flat and the camera still during typing,
so code remains readable and unchanged regions compress well in the README GIF.
After reviewing the outputs, copy `graffitty-nvim-demo.gif` to `docs/demo.gif`
in the graffitty.nvim checkout; its README references that local asset.

Source footage and capture evidence are tracked by `assets.dvc`. The current take is
`gpui-20261223`. To keep a new take,
pull the saved ones first, copy it into `assets/takes/`, then:

```sh
dvc add videos/graffitty-nvim/assets
dvc status videos/graffitty-nvim/assets.dvc
```

Disposable recording environments are excluded by `videos/.dvcignore`.
