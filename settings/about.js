/* Settings → About: the version, the third-party licenses and Copy diagnostics (op diagnostics, answered by its id). */
'use strict';
const diagWait = new Map();   // diagnostics by id; its reply settles it (state.js onHost)
let diagSeq = 0;

function aboutPage() {
  const row = (icon, name, what) => h('div.lrow', h('span.ico-c', libIcon(icon, 16)), h('span.nm', name), h('span.r', what));
  const card = h('div.lg.sys-card',
    row('info-circle', 'Version', S.light ? `${S.name} ${S.version}` : S.version),
    row('multiple-pages', 'Third-party licenses', h('button.btn.sm', { type: 'button', onclick: () => builtinRefresh(b => openNotices(b.notices)) }, 'Licenses')),
    row('activity', 'Diagnostics', h('button.btn.sm', { type: 'button', onclick: copyDiagnostics }, 'Copy diagnostics')));
  return { cls: '', canvas: h('div.col.center', card) };
}

/* The versions and the log's scrubbed tail (diag::report, read on a worker) onto the clipboard, for a bug report */
async function copyDiagnostics(e) {
  const done = busyBtn(e.currentTarget), id = ++diagSeq;
  const r = await new Promise(resolve => { diagWait.set(id, resolve); host.post({ op: 'diagnostics', id }); });
  done();
  if (r.error) { toast({ text: r.error }); return; }
  await copyText(r.text);
  toast({ text: 'Diagnostics copied' });
}
