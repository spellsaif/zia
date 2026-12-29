# Zia website

The official Zia landing page and runtime documentation. The site is static and includes the source for its Motion-powered interactions, six original mascot scenes (60 FPS WebP, GIF fallbacks, and still images), locally hosted fonts, and 15 documentation topics.

## Development

From this directory:

```sh
npm ci
npm run build
python3 -m http.server 8000 --directory dist
```

Open http://localhost:8000. Edit `dist/index.html`, `dist/motion-theme.css` and `dist/docs/content.js` for content and presentation. Motion source lives in `src/motion.js`; rebuild after editing. The checked-in `dist/motion.js` bundle makes the site usable without a build.

The optional `scripts/smooth-mascot-loops.sh` regenerates the 60 FPS WebP loops from the original GIF keyframes using pose-preserving interpolation. Facial expressions retain their original artwork and transparent edges are encoded directly. It requires FFmpeg, Node.js and Bash. Mascots repeat automatically with a brief resting beat while visible, and stop outside the viewport or in a background tab. The website respects the browser's reduced-motion preference.

## Publishing

The repository's Website Pages workflow builds and publishes `website/dist` to GitHub Pages when the website changes on `main`. In **Settings → Pages**, select **GitHub Actions** as the source. The project site uses relative asset and documentation URLs so it works beneath the repository path.
