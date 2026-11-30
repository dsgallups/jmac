import { describe, expect, it } from 'vitest';
import { artifactName, bytes, duration, localDate, localDateTime, localTime, percent } from './format.ts';

describe('format', () => {
  it('sizes in decimal units, like Finder', () => {
    expect(bytes(0)).toBe('0 bytes');
    expect(bytes(1)).toBe('1 byte');
    expect(bytes(999)).toBe('999 bytes');
    expect(bytes(812_000)).toBe('812 KB');
    expect(bytes(490_000_000)).toBe('490 MB');
    expect(bytes(5_490_000_000)).toBe('5.5 GB');
    expect(bytes(null)).toBe('—');
    expect(bytes(-1)).toBe('—');
  });

  it('percent is whole, clamped and needs a total', () => {
    expect(percent(25, 100)).toBe(25);
    expect(percent(1, 3)).toBe(33);
    expect(percent(150, 100)).toBe(100);
    expect(percent(5, null)).toBeNull();
    expect(percent(5, 0)).toBeNull();
  });

  it('durations and artifact names', () => {
    expect(duration(850)).toBe('850 ms');
    expect(duration(1234)).toBe('1.2 s');
    expect(duration(125_000)).toBe('2 min 5 s');
    expect(duration(null)).toBe('—');
    expect(artifactName('renderer/dxmt-0.80')).toBe('dxmt-0.80');
    expect(artifactName('plain')).toBe('plain');
  });

  it("shows the core's UTC times in this Mac's zone, and text it cannot parse as it came", () => {
    const at = '2026-11-09T10:00:41Z';
    const d = new Date(at);
    expect(localTime(at)).toBe(d.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' }));
    expect(localDateTime(at)).toBe(d.toLocaleString(undefined, { year: 'numeric', month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' }));
    expect(localDate(at)).toBe(d.toLocaleDateString(undefined, { year: 'numeric', month: 'short', day: 'numeric' }));
    for (const f of [localTime, localDateTime, localDate]) expect(f('not a time')).toBe('not a time');
  });
});
