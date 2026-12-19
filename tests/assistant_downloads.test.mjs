import assert from 'node:assert/strict';
import test from 'node:test';
import { build } from 'esbuild';
import { parseHTML } from 'linkedom';
import MarkdownIt from 'markdown-it';

const compiled = await build({bundle:true, entryPoints:['rust/crates/als-server/src/static/js/codex_agent/markdown.ts'],format:'esm',platform:'node',write:false});
const {attachAssistantDownloads, renderEventMarkdownInto, setMarkdownLinkHandlers} = await import('data:text/javascript;base64,' + Buffer.from(compiled.outputFiles[0].text).toString('base64'));

test('visible assistant files expose native links without intercepting browser actions', async t => {
  let now = Date.now();
  t.mock.method(Date, 'now', () => now);
  let visible;
  globalThis.IntersectionObserver = class {
    constructor(callback) { visible = isIntersecting => callback([{isIntersecting}]); }
    observe() {}
  };
  const {window,document}=parseHTML('<html><body><div class="message-body"><div class="markdown-body"></div></div></body></html>');
  Object.assign(globalThis,{window,document,markdownit:MarkdownIt,HTMLElement:window.HTMLElement,HTMLButtonElement:window.HTMLButtonElement,HTMLAnchorElement:window.HTMLAnchorElement,Element:window.Element});
  const row=document.body;
  const container=row.querySelector('.markdown-body');
  renderEventMarkdownInto(container,'[zip](/project/file%20name.zip) [source](/project/file.ts#L1) [line](/project/file.ts:2) [url](https://host/file) [directory](/folder/) [network](//host/file)');
  const requests=[];
  const issue=async path=>{requests.push(path);return 'http://host/api/app/als-rs/proxy/api/downloads/token'};
  row.dataset.messageRole='user';
  attachAssistantDownloads(row,issue);
  assert.equal(row.querySelector('.als-download'),null);
  row.dataset.messageRole='assistant';
  attachAssistantDownloads(row,issue);
  attachAssistantDownloads(row,issue);
  assert.equal(row.querySelectorAll('.als-download').length,1);
  assert.deepEqual(requests,[]);
  let routed = false;
  setMarkdownLinkHandlers({openExternalUrl: () => { routed = true; }, openFilePath: () => { routed = true; }});
  const link = row.querySelector('a.als-download[download]');
  assert.equal(link.hidden, true);
  visible(true);
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(requests,['/project/file name.zip']);
  assert.equal(link.hidden, false);
  assert.equal(link.textContent, 'Download');
  assert.equal(link.href, 'http://host/api/app/als-rs/proxy/api/downloads/token');
  assert.equal(link.getAttribute('download'),'file name.zip');
  for (const type of ['click','contextmenu']) {
    const event = new window.Event(type, {bubbles:true,cancelable:true});
    link.dispatchEvent(event);
    assert.equal(event.defaultPrevented, false);
  }
  assert.equal(routed, false);
  assert.equal(requests.length, 1);
  assert.equal(row.querySelector('a').getAttribute('href'),'/project/file%20name.zip');
  visible(false);
  now += 60_000;
  visible(true);
  assert.equal(requests.length, 1);
  visible(false);
  now += 8 * 60_000;
  visible(true);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(requests.length, 2);
  visible(false);
});
