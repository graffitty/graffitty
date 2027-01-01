# Store screenshots

One command takes the pictures, one puts them in frames with captions.

```sh
mise run store:build     # The test apps for iOS and Android.
mise run store:capture   # Every device in config.toml.
mise run store:compose   # Frames, backgrounds, captions.
```

Look at every picture in `tools/store_screenshots/pictures/store/` before you upload it.

## Keep the pictures

`pictures/` is in DVC: `raw` as taken, `store` with frames and captions. So is `fonts/`. After a change:

```sh
dvc add tools/store_screenshots/pictures tools/store_screenshots/fonts
git add tools/store_screenshots/pictures.dvc tools/store_screenshots/fonts.dvc
```

## Upload them

| Store | Where | Folder in `pictures/store/` |
| --- | --- | --- |
| Google Play | Phone | `android-phone` |
| Google Play | 7-inch and 10-inch tablet | `android-tablet`, in both |
| Google Play | Foldable | `android-fold`: folded, square and 4:3 pictures in one set |
| Google Play | Feature graphic | `play-feature-graphic.png` |
| App Store | iPhone with Dynamic Island, medium screen (required) | `iphone` |
| App Store | iPhone with Dynamic Island, large screen | `iphone-large` |
| App Store | iPhone Duo | `iphone-duo`: folded and open pictures in one set |
| App Store | iPad, 13-inch | `ipad` |
| YouTube | Channel banner | `youtube-banner-en.png` |
| YouTube | Channel banner, Graffitty Korea | `youtube-banner-ko.png` |

The stores need nothing from `raw`. `banner-large.png` is for websites and posts.

## Rebuild only the YouTube banners

```sh
uv run tools/store_screenshots/compose.py --youtube
```

It reads the phone and tablet pictures in `pictures/raw` and writes only
`youtube-banner-en.png` and `youtube-banner-ko.png`. Everything a phone shows
is in the middle 1546 x 423.

The Korean font is `fonts/Pretendard-SemiBold.otf`, in DVC with its licence
(SIL OFL 1.1). To get it again, download from
[Pretendard v1.3.9](https://github.com/orioncactus/pretendard/tree/v1.3.9):
`packages/pretendard/dist/public/static/Pretendard-SemiBold.otf` and `LICENSE`.

## Set up once

1. `podman machine init`, then `podman machine start`.
2. Install Xcode with an iOS simulator, and `brew install xcodegen`. The iPhone Duo
   needs Xcode 27.1 or later: `xcodebuild -downloadPlatform iOS` also gets its own runtime.
3. Copy `config.example.toml` to `config.toml` and list your devices. Git ignores it.
4. For the 3D world: put `bistro-world` beside this checkout, or set `GRAFFITTY_BISTRO_PACK`.

For a real Android device, also turn on USB debugging, install Gboard, and unlock
it. Its settings are put back, and the installed Graffitty is not touched: the
test app has its own ID and is removed afterwards.

## Take one again

```sh
uv run tools/store_screenshots/capture.py iphone --scene graph
uv run tools/store_screenshots/compose.py iphone
```

| Scene | Shows |
| --- | --- |
| `computers` | The server list: a Mac, a Windows PC, a Linux server |
| `terminals` | A terminal and Chromium: one above the other on a phone, side by side on a tablet |
| `terminal` | One agent on the whole screen. Phones only |
| `agents` | The side list opened wide. Phones, and the iPhone Duo's open screen: a tablet shows it in every scene |
| `graph` | Three agents wired together |
| `world` | Six agents in the Bistro world |

## Change something

| What | Where |
| --- | --- |
| Captions and colours | `captions.toml` |
| Picture sizes | `store` in `config.toml` |
| Which scenes the iPhone Duo shows folded or open | `scenes` in `config.toml` |
| Computers, files, the shell | `stage.py` |
| Scenes | `scenes.py` |

<details>
<summary>How it stays apart from your own Graffitty</summary>

- Three private servers with empty homes play the three computers.
- Shells run in an offline Podman container. Agents are `gft dev node-mock claude`
  and `gft dev node-mock codex`, which call no model.
- Names, addresses and usage numbers are staged in the test app only.
- The web page is `site/`, on port 8000 of this Mac. Do not show another company's
  page: store rules and trademarks.
- Each simulator is made for this and wiped on each run.

</details>

**Bistro needs a credit.** Its license is CC BY 4.0. Put this in the store text:
“3D world: Amazon Lumberyard Bistro, Open Research Content Archive (ORCA), CC BY 4.0.”
