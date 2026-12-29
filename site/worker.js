// Serves https://swoop.inpriv.xyz from this repository, so a push updates the
// site within about five minutes. Runs as a Cloudflare Worker.

const SOURCES = [
  'https://raw.githubusercontent.com/Inpriv/swoop/main/',
  'https://cdn.jsdelivr.net/gh/Inpriv/swoop@main/',
];
const TYPES = {
  html: 'text/html; charset=utf-8', css: 'text/css; charset=utf-8', js: 'text/javascript; charset=utf-8', svg: 'image/svg+xml',
  txt: 'text/plain; charset=utf-8', jpg: 'image/jpeg', mp4: 'video/mp4', woff2: 'font/woff2',
};
const HEADERS = {
  'content-security-policy': "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data: blob:; media-src 'self'; font-src 'self'; form-action 'none'; base-uri 'none'; frame-ancestors 'none'",
  'strict-transport-security': 'max-age=31536000',
  'x-content-type-options': 'nosniff',
  'referrer-policy': 'no-referrer',
  'permissions-policy': 'camera=(), microphone=(), geolocation=()',
};

function fileFor(path) {
  if (path === '/') return 'site/index.html';
  if (path === '/film.mp4') return 'docs/film.mp4';
  if (/^\/wallpapers\/[a-z-]+\.jpg$/.test(path)) return path.slice(1);
  if (/^\/(app|scene|marks)\.js$|^\/(style\.css|icon\.svg)$|^\/(media|fonts)\/[a-z]+\.(jpg|mp4|woff2)$|^\/fonts\/OFL\.txt$/.test(path)) return 'site' + path;
  return null;
}

export default {
  async fetch(request) {
    const url = new URL(request.url), file = fileFor(url.pathname);
    if (url.protocol === 'http:') { url.protocol = 'https:'; return Response.redirect(url, 301); }
    if (request.method !== 'GET' && request.method !== 'HEAD') return new Response('Method not allowed', { status: 405, headers: { ...HEADERS, allow: 'GET, HEAD' } });
    if (!file) return new Response('There is nothing here. Try https://swoop.inpriv.xyz', { status: 404, headers: { ...HEADERS, 'content-type': TYPES.txt } });

    const ask = new Headers(), range = request.headers.get('range');
    if (range) ask.set('range', range);
    let found;
    for (const source of SOURCES) {
      found = await fetch(source + file, { method: request.method, headers: ask, cf: { cacheEverything: true, cacheTtlByStatus: { '200-299': 300, '400-599': 0 } } }).catch(() => null);
      if (found && (found.ok || found.status === 416)) break;
    }
    if (!found || !(found.ok || found.status === 416)) return new Response('The site could not be loaded. Please try again in a minute', { status: 502, headers: { ...HEADERS, 'content-type': TYPES.txt, 'cache-control': 'no-store' } });

    const headers = new Headers(HEADERS);
    headers.set('content-type', TYPES[file.split('.').pop()]);
    headers.set('cache-control', /\.(woff2|mp4|jpg)$/.test(file) ? 'public, max-age=86400' : 'public, max-age=300');
    headers.set('accept-ranges', 'bytes');
    for (const h of ['content-length', 'content-range', 'etag']) if (found.headers.has(h) && !found.headers.has('content-encoding')) headers.set(h, found.headers.get(h));
    return new Response(found.body, { status: found.status, headers });
  },
};
