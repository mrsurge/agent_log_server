// The frame gets an opaque origin. Never add allow-same-origin or mount
// generated markup in the conversation DOM.
const previewPolicy = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; base-uri 'none'; form-action 'none'";

export function attachHtmlPreviews(row: HTMLElement): void {
  row.querySelectorAll<HTMLElement>('pre > code.language-html-preview').forEach(code => {
    const pre = code.parentElement;
    const source = code.textContent ?? '';
    if (!pre || pre.dataset.htmlPreview || !source.trim() || source.length > 128_000) return;
    pre.dataset.htmlPreview = 'true';
    const card = document.createElement('section');
    card.setAttribute('aria-label', 'HTML preview');
    const controls = document.createElement('div');
    const details = document.createElement('details');
    const summary = document.createElement('summary');
    summary.textContent = 'View source';
    let frame: HTMLIFrameElement | undefined;

    function button(label: string, action: () => void): HTMLButtonElement {
      const element = document.createElement('button');
      element.type = 'button';
      element.textContent = label;
      element.addEventListener('click', action);
      controls.append(element);
      return element;
    }
    button('Play HTML preview', () => {
      if (frame) return;
      frame = document.createElement('iframe');
      frame.title = 'Generated HTML preview';
      frame.sandbox.add('allow-scripts');
      frame.referrerPolicy = 'no-referrer';
      frame.style.cssText = 'display:block;width:100%;height:20rem;border:0;background:white';
      frame.srcdoc = '<!doctype html><meta http-equiv="Content-Security-Policy" content="' +
        previewPolicy + '"><meta name="viewport" content="width=device-width, initial-scale=1">' + source;
      card.insertBefore(frame, details);
      stop.disabled = false;
      expand.disabled = false;
    });
    const stop = button('Stop', () => {
      frame?.remove();
      frame = undefined;
      stop.disabled = true;
      expand.disabled = true;
      card.style.cssText = '';
      expand.textContent = 'Expand';
      if (document.fullscreenElement === card) void document.exitFullscreen().catch(() => {});
    });
    const expand = button('Expand', () => {
      if (card.style.position === 'fixed') {
        card.style.cssText = '';
        if (frame) frame.style.height = '20rem';
        expand.textContent = 'Expand';
      } else if (document.fullscreenElement === card) {
        void document.exitFullscreen().catch(() => {});
      } else {
        const fallback = () => {
          if (!frame || !card.isConnected) return;
          card.style.cssText = 'position:fixed;inset:0;z-index:2147483647;background:#161b22;overflow:auto';
          frame.style.height = 'calc(100dvh - 4rem)';
          expand.textContent = 'Collapse';
        };
        if (card.requestFullscreen) void card.requestFullscreen().catch(fallback);
        else fallback();
      }
    });
    card.addEventListener('fullscreenchange', () => {
      const full = document.fullscreenElement === card;
      card.style.background = full ? '#161b22' : '';
      if (frame) frame.style.height = full ? 'calc(100dvh - 4rem)' : '20rem';
      expand.textContent = full ? 'Collapse' : 'Expand';
    });
    stop.disabled = true;
    expand.disabled = true;
    pre.replaceWith(card);
    details.append(summary, pre);
    card.append(controls, details);
  });
}
