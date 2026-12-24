# wingdrive.org

The WingDrive website: an [Astro](https://astro.build) static site in English (`/`) and Brazilian
Portuguese (`/pt/`), with a canvas sparkle layer over the hero art, a Three.js library scene and
SVG animations. It is a standalone Bun project with its own `bun.lock`, outside the root workspace.

```bash
cd website && bun install && bun run dev   # http://localhost:4321
bun run build                                  # static output in website/dist/
```

## Content

- Marketing copy for both languages: `src/i18n/strings.ts`.
- Docs: `src/content/docs/en/*.md` and `src/content/docs/pt/*.md`, same file names.
- The changelog page renders the root `CHANGELOG.md` (copied into `src/data/` on every dev and
  build run, not committed).
- The download page reads the latest GitHub Release at build time.

## Assets

- `raw-assets/gen/`: generated art, the source of every size in `public/img/art/`.
- App screenshots come from `../docs/public/Wing*.webp`.
- `raw-assets/blender/winged_drive.py`: the Blender scene behind `public/video/winged-drive.*`
  (`blender -b -P winged_drive.py -- <out-dir> anim`, then encode the frames with ffmpeg).
- `raw-assets/blender/drive_loop.py`: an earlier 120-frame turntable loop of the drive, kept for
  reference (`blender -b -P drive_loop.py -- <out-dir>`).
- `raw-assets/promo/`: the generator of the media kit in `/media-kit`, and the earlier promo videos. See its README.
- `public/video/`: the films of the home page and the README. `/media-kit/README.md` lists them. A film that replaces
  another one needs a redirect in `public/.htaccess`, because other sites link to the files.
- `bun run assets` rebuilds the image sizes, the hero sparkle points
  (`src/data/hero-points.json`), favicons, manifest icons and `public/og.png`.

## Deploy

`.github/workflows/website.yml` builds every pull request that touches `website/` and deploys
`main` to Hostinger over SSH (rsync into `domains/wingdrive.org/public_html`). It also redeploys
after each `WingDrive Release` run and daily, so new releases reach the download page and the
changelog with no manual step. Credentials live only in the `website` GitHub environment.
`public/.htaccess` forces HTTPS, sets the 404 page and cache headers.

## Publishing a blog post

Create matching Markdown files in `src/content/blog/en/` and `src/content/blog/pt/`.
Use the same lowercase, hyphenated filename in both directories. The filename
becomes the URL, so keep it stable. Set localized `title` and `description`,
a quoted ISO `date` and a `category` of `benchmarks`, `tests`, `engineering`
or `releases`. The build validates that dates and categories match across languages.

Run `bun run build` in this directory. Check both indexes, the language switch
on each article and the two RSS feeds at `/blog/rss.xml` and `/pt/blog/rss.xml`.
A merge to main publishes both translations immediately. Keep drafts on a branch.
Use a permanent link to the tested revision for benchmark data and describe
the machine, workload and limits. Link release articles to the published tag.
