// The frame-time chart of /diagnostics (MILESTONES WP-4.8 task 2; M4 contracts D9): a session's
// `session_frames` series as SVG geometry. The page draws it with SVG attributes only, because the
// CSP allows no inline styles (`style-src 'self'`). Frame times are thousandths of a millisecond.
import type { FrameSeries } from '#lib/bindings.ts';

export type FrameChart = {
  width: number;
  height: number;
  /** The `points` attribute of the polyline, `x,y` pairs. */
  points: string;
  /**
   * The first steady frame (Game Mode on + 1 s) as `FrameSeries.steadyFrom` gives it, a frame
   * index, if the session got there. It is not drawn: the x axis is time and the points are
   * downsampled, so an index has no place on it (contract-changes "M4: WP-4.8" R9 asks for its time).
   */
  steadyFrom: number | null;
  /** Reference lines at one and two refresh intervals of a 60 Hz display, inside the plot. */
  refs: Array<{ y: number; milli: number }>;
  /** The y axis' top, in thousandths of a millisecond. */
  topMilli: number;
  /** The slowest frame in the series. */
  maxMilli: number;
};

/** One and two 60 Hz refresh intervals. */
export const REFS_MILLI: readonly number[] = [16_667, 33_333];

const round = (n: number) => Math.round(n * 10) / 10;

/**
 * The chart of `s` in a `width` × `height` box. x follows time since Play, y the frame time from 0
 * at the bottom to `topMilli` at the top (the slowest frame plus a tenth, at least two refreshes).
 * A series with no points gives an empty `points`.
 */
export function frameChart(s: FrameSeries, width = 640, height = 160): FrameChart {
  const pts = s.points;
  const maxMilli = pts.reduce((m, p) => Math.max(m, p.frameMilli), 0);
  const topMilli = Math.max(Math.ceil(maxMilli * 1.1), REFS_MILLI[0] ?? 16_667);
  const t0 = pts[0]?.tMs ?? 0;
  const t1 = pts.at(-1)?.tMs ?? t0;
  const span = Math.max(1, t1 - t0);
  const x = (t: number) => (pts.length === 1 ? width / 2 : ((t - t0) / span) * width);
  const y = (milli: number) => height - (Math.min(milli, topMilli) / topMilli) * height;
  const points = pts.map((p) => `${round(x(p.tMs))},${round(y(p.frameMilli))}`).join(' ');
  const steadyFrom = s.steadyFrom !== null && s.frames > 0 ? Math.max(0, Math.min(s.steadyFrom, s.frames - 1)) : null;
  const refs = REFS_MILLI.filter((m) => m <= topMilli).map((milli) => ({ y: round(y(milli)), milli }));
  return { width, height, points, steadyFrom, refs, topMilli, maxMilli };
}
