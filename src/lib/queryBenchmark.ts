/** Pure latency percentile and benchmark comparison engine. */

export interface BenchmarkSummary {
  count: number;
  minMs: number;
  avgMs: number;
  p50Ms: number;
  p95Ms: number;
  p99Ms: number;
  maxMs: number;
  stddevMs: number;
  qps: number;
}

export interface BenchmarkComparison {
  p50DeltaPct: number;
  p95DeltaPct: number;
  speedupFactor: number;
  verdict: 'faster' | 'neutral' | 'slower';
}

const round = (value: number): number => (Number.isFinite(value) ? Math.round(value * 1000) / 1000 : 0);

function percentile(sorted: number[], fraction: number): number {
  if (sorted.length === 0) return 0;
  const index = Math.max(0, Math.min(sorted.length - 1, Math.ceil(fraction * sorted.length) - 1));
  return sorted[index];
}

/** Aggregate latency samples into percentiles, spread and throughput. */
export function summarizeLatencySamples(samplesMs: number[], totalWallMs?: number): BenchmarkSummary {
  const samples = (Array.isArray(samplesMs) ? samplesMs : []).filter(
    (value): value is number => typeof value === 'number' && Number.isFinite(value) && value >= 0
  );
  if (samples.length === 0) {
    return {
      count: 0,
      minMs: 0,
      avgMs: 0,
      p50Ms: 0,
      p95Ms: 0,
      p99Ms: 0,
      maxMs: 0,
      stddevMs: 0,
      qps: 0,
    };
  }
  const sorted = [...samples].sort((a, b) => a - b);
  const sum = samples.reduce((total, value) => total + value, 0);
  const mean = sum / samples.length;
  const variance = samples.reduce((total, value) => total + (value - mean) * (value - mean), 0) / samples.length;
  const wall = typeof totalWallMs === 'number' && Number.isFinite(totalWallMs) && totalWallMs > 0
    ? totalWallMs
    : sum;
  return {
    count: samples.length,
    minMs: round(sorted[0]),
    avgMs: round(mean),
    p50Ms: round(percentile(sorted, 0.5)),
    p95Ms: round(percentile(sorted, 0.95)),
    p99Ms: round(percentile(sorted, 0.99)),
    maxMs: round(sorted[sorted.length - 1]),
    stddevMs: round(Math.sqrt(Math.max(0, variance))),
    qps: wall > 0 ? round((samples.length / wall) * 1000) : 0,
  };
}

/** Compare a candidate run against a baseline using p50/p95 deltas. */
export function compareBenchmarks(
  baseline: BenchmarkSummary,
  candidate: BenchmarkSummary
): BenchmarkComparison {
  const p50DeltaPct =
    baseline.p50Ms > 0 ? round(((candidate.p50Ms - baseline.p50Ms) / baseline.p50Ms) * 100) : 0;
  const p95DeltaPct =
    baseline.p95Ms > 0 ? round(((candidate.p95Ms - baseline.p95Ms) / baseline.p95Ms) * 100) : 0;
  const speedupFactor =
    candidate.p50Ms > 0 ? round(baseline.p50Ms / candidate.p50Ms) : baseline.p50Ms > 0 ? 0 : 1;
  const verdict: BenchmarkComparison['verdict'] =
    p50DeltaPct <= -5 ? 'faster' : p50DeltaPct >= 5 ? 'slower' : 'neutral';
  return { p50DeltaPct, p95DeltaPct, speedupFactor, verdict };
}
