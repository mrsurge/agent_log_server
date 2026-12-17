import assert from 'node:assert/strict';
import test from 'node:test';
import { build } from 'esbuild';
import { parseHTML } from 'linkedom';
import MarkdownIt from 'markdown-it';

const compiled = await build({bundle:true, entryPoints:['rust/crates/als-server/src/static/js/codex_agent/markdown.ts'],format:'esm',platform:'node',write:false});
const {attachAssistantDownloads, renderEventMarkdownInto} = await import('data:text/javascript;base64,' + Buffer.from(compiled.outputFiles[0].text).toString('base64'));

test('only finalized assistant file links gain actions and clicking issues a scoped link', async () => {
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
  let download;
  window.HTMLAnchorElement.prototype.click=function(){ download=[this.href,this.getAttribute('download')]; };
  row.querySelector('.als-download').click();
  await new Promise(resolve=>setImmediate(resolve));
  assert.deepEqual(requests,['/project/file name.zip']);
  assert.deepEqual(download,['http://host/api/app/als-rs/proxy/api/downloads/token','file name.zip']);
  assert.equal(row.querySelector('a').getAttribute('href'),'/project/file%20name.zip');
  let copied;
  Object.defineProperty(globalThis, 'navigator', {configurable:true,value:{clipboard:{writeText:async url=>{copied=url;}}}});
  row.querySelector('.als-download').dispatchEvent(new window.Event('contextmenu',{cancelable:true}));
  await new Promise(resolve=>setImmediate(resolve));
  assert.equal(copied,download[0]);
});
