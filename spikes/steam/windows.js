// osascript -l JavaScript spikes/steam/windows.js [substring]
// Lists on-screen windows (id, owner pid/name, title, bounds) whose owner name or title matches.
ObjC.import('CoreGraphics');
ObjC.import('Foundation');
function run(argv) {
  const filt = (argv[0] || '').toLowerCase();
  const list = ObjC.castRefToObject($.CGWindowListCopyWindowInfo($.kCGWindowListOptionAll, 0));
  const out = [];
  for (let i = 0; i < list.count; i++) {
    const w = list.objectAtIndex(i);
    const g = k => { const v = w.objectForKey(k); return v.isNil() ? '' : ObjC.unwrap(v); };
    const owner = String(g('kCGWindowOwnerName')), title = String(g('kCGWindowName'));
    if (filt && !(owner.toLowerCase().includes(filt) || title.toLowerCase().includes(filt))) continue;
    const b = w.objectForKey('kCGWindowBounds');
    const bounds = b.isNil() ? '' : ['X','Y','Width','Height'].map(k => ObjC.unwrap(b.objectForKey(k))).join(',');
    out.push([g('kCGWindowNumber'), g('kCGWindowOwnerPID'), owner, JSON.stringify(title), 'layer=' + g('kCGWindowLayer'), 'onscreen=' + g('kCGWindowIsOnscreen'), bounds].join('\t'));
  }
  return out.join('\n');
}
