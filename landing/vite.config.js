import { defineConfig, loadEnv } from 'vite';
import { resolve } from 'node:path';
import { readFileSync } from 'node:fs';

// 한국어 `/`와 영어 `/en/`을 각각의 HTML로 만든다. VITE_SITE_URL이 있으면 canonical·hreflang·og:url·og:image(절대 URL)를 넣는다.
// JSON-LD의 softwareVersion은 config.js의 DOWNLOAD_VERSION으로 채운다.
export default defineConfig(({ mode }) => {
  const env = loadEnv(mode, process.cwd(), 'VITE_');
  const site = (env.VITE_SITE_URL || '').replace(/\/$/, '');
  // 버전은 src/config.js의 DOWNLOAD_VERSION 한 곳에서만 바꾼다. HTML의 %DOWNLOAD_VERSION%(JSON-LD)을 이 값으로 채운다
  const version = readFileSync(resolve(__dirname, 'src/config.js'), 'utf8').match(/DOWNLOAD_VERSION = '([^']+)'/)?.[1];
  if (!version) throw new Error('src/config.js에서 DOWNLOAD_VERSION을 찾지 못했습니다.');
  // 배포 피드에 현재 버전의 설치 파일이 올라온 뒤에만 다운로드를 연다.
  const feed = readFileSync(resolve(__dirname, 'public/updates/appcast.xml'), 'utf8');
  const available = feed.includes(`/releases/download/v${version}/Stology-Local-${version}-arm64.dmg"`);
  return {
    define: { __DOWNLOAD_AVAILABLE__: JSON.stringify(available) },
    build: { rollupOptions: { input: { main: resolve(__dirname, 'index.html'), en: resolve(__dirname, 'en/index.html'), notfound: resolve(__dirname, '404.html') } } },
    plugins: [{
      name: 'stology-locale-head',
      transformIndexHtml(html, ctx) {
        // 404는 색인하지 않는 안내 페이지라 공유·canonical·hreflang 태그를 넣지 않는다
        if (/[\\/]404\.html$/.test(ctx.filename) || ctx.path === '/404.html') return html;
        const isEn = /[\\/]en[\\/]index\.html$/.test(ctx.filename) || ctx.path?.startsWith('/en/');
        const page = isEn ? '/en/' : '/';
        const og = isEn ? '/og-en.jpg' : '/og-ko.jpg';
        const tags = [{ tag: 'meta', attrs: { property: 'og:image', content: site ? site + og : og }, injectTo: 'head' }, { tag: 'meta', attrs: { property: 'og:image:width', content: '1200' }, injectTo: 'head' }, { tag: 'meta', attrs: { property: 'og:image:height', content: '630' }, injectTo: 'head' }, { tag: 'meta', attrs: { name: 'twitter:image', content: site ? site + og : og }, injectTo: 'head' }];
        // 원본 경로를 HTML에 직접 쓰면 Vite가 번들 외에 문구 파일을 한 벌 더 복사한다.
        const locale = `/src/i18n/${isEn ? 'en' : 'ko'}.js`;
        const chunk = Object.values(ctx.bundle || {}).find(c => c.type === 'chunk' && c.facadeModuleId?.endsWith(locale));
        if (chunk) tags.push({ tag: 'link', attrs: { rel: 'modulepreload', crossorigin: '', href: '/' + chunk.fileName }, injectTo: 'head-prepend' });
        if (site) {
          tags.push(
            { tag: 'link', attrs: { rel: 'canonical', href: site + page }, injectTo: 'head' },
            { tag: 'link', attrs: { rel: 'alternate', hreflang: 'ko', href: site + '/' }, injectTo: 'head' },
            { tag: 'link', attrs: { rel: 'alternate', hreflang: 'en', href: site + '/en/' }, injectTo: 'head' },
            { tag: 'link', attrs: { rel: 'alternate', hreflang: 'x-default', href: site + '/' }, injectTo: 'head' },
            { tag: 'meta', attrs: { property: 'og:url', content: site + page }, injectTo: 'head' },
          );
        }
        return { html: html.replaceAll('%DOWNLOAD_VERSION%', version), tags };
      },
    }],
  };
});
