# farpane.wapenshaw.dev

Farpane's website: static pages made with [Astro](https://docs.astro.build) and served by Cloudflare as a static-assets Worker, with a little code for the video on the start page. It's separate from the app.

```sh
cd site
npm ci
npm run dev        # shows changes as you save them, at http://localhost:4321/
npm run preview    # the finished page with its security headers, at http://127.0.0.1:4173/
npm run deploy     # needs CLOUDFLARE_API_TOKEN in the environment
```

| Page | Where its text is |
| --- | --- |
| `/`, `/features`, `/windows`, `/linux` | `src/pages/` |
| `/guide`, `/privacy` | `docs/GUIDE.md` and `docs/PRIVACY.md` |
| `/changelog` | `CHANGELOG.md`, which release-please writes |

`src/pages/sitemap.xml.ts` finds the pages by itself.

The site goes live with each release, or by hand with `gh workflow run site.yml`. A change on `main` is only built. The downloads are those of the latest release: `site.yml` asks GitHub for its tag and passes it in `FARPANE_TAG`, and a deploy without a release fails. Without the tag, a build takes the version in `Cargo.toml`. A deploy needs two repository secrets: `CLOUDFLARE_API_TOKEN`, from Cloudflare's "Edit Cloudflare Workers" template and limited to this account and the zone `wapenshaw.dev`, and `CLOUDFLARE_ACCOUNT_ID`.

## The start page

The page is complete without a script: a drawn lake (`src/components/Scene.astro`), the app's window and pictures. `src/scripts/start.ts` then loads the same lake in 3D (`src/scripts/lake.ts`, with [three.js](https://threejs.org)), which follows the scrolling. It leaves the page as it is if the visitor asked their system for less motion or their browser to save data, or if the browser cannot draw 3D fast. The scene is drawn only while it is in view. A slow PC gets a coarser picture, and one that is far too slow gets a still one.

- To look at the page without the scene, turn off animations in the system's settings.
- `src/assets/session.mp4` is a recording of Farpane with a drawn Mac desktop, 1440 wide and without sound. `session.webp` is its first frame. Never record a real person's Mac for it.
- `lake.webp` is the wallpaper on the other screens.

## Details

- The waterline of the scene continues the floor line inside the app's window. `--below` in `src/styles/site.css` does it, from the pixel row of that line in `window.webp`. After a new picture of the app, measure the row again.
- `src/assets/window.webp` is a lossless copy of a PNG of the app's window, made with `ffmpeg -i dark.png -c:v libwebp -lossless 1`.
- `public/og.png`, the link-preview card, is a screenshot of the start page itself at 1200 × 630, without its button. Take it again when the page changes.
- `public/driver.mp4` is the cartoon on the start page, 720 wide and with sound effects only. It loads when somebody plays it. Cloudflare's static files ignore `Range` requests, which Safari needs to play a video, so `src/worker.ts` answers them for that one file.
- `public/licenses/three.txt` has the license of three.js, which the built script leaves out. Copy it again from `node_modules/three/LICENSE` with a new version.
- `public/favicon.ico` is Farpane's own icon. `public/apple-touch-icon.png` is the same picture at 180 px with its corners filled.
- The Content-Security-Policy in `public/_headers` allows no inline styles or scripts, and the build stops if a page has one. It allows Cloudflare Web Analytics, whose script Cloudflare adds to the page.
