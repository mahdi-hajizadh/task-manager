import React, { useEffect, useId, useRef, useState } from "react";

export interface SparkSeries {
  name: string;
  data: (number | null)[];
  color: string;
}

interface SparkChartProps {
  title: string;
  subtitle?: string;
  series: SparkSeries[];
  maxVal: number;
  unit: string;
  height?: number;
}

const HISTORY_LEN = 60;

export const SparkChart: React.FC<SparkChartProps> = ({
  title,
  subtitle,
  series,
  maxVal,
  unit,
  height = 126,
}) => {
  const uid = useId().replace(/:/g, "");
  const containerRef = useRef<HTMLDivElement | null>(null);
  const [viewW, setViewW] = useState(520);

  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;
    const updateWidth = () => {
      const w = Math.round(el.clientWidth);
      if (w >= 160) setViewW(w);
    };
    updateWidth();
    const ro = new ResizeObserver(updateWidth);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const viewH = height;
  const safeMax = Math.max(0.01, maxVal);
  const padTop = 8;
  const padBottom = 6;
  const padX = 4;
  const plotW = Math.max(1, viewW - padX * 2);
  const plotH = viewH - padTop - padBottom;

  let hasAnyData = false;

  const rendered = series.map((s, sIdx) => {
    const count = s.data.length;
    const segments: { x: number; y: number }[][] = [];
    let current: { x: number; y: number }[] = [];

    s.data.forEach((val, idx) => {
      if (val !== null && Number.isFinite(val)) {
        hasAnyData = true;
        // Start from the LEFT edge (x = padX) and grow rightward across the full chart
        const tx = Math.max(0, Math.min(1, idx / (HISTORY_LEN - 1)));
        const ty = Math.max(0, Math.min(1, val / safeMax));
        current.push({
          x: padX + tx * plotW,
          y: padTop + plotH * (1 - ty),
        });
      } else if (current.length > 0) {
        segments.push(current);
        current = [];
      }
    });
    if (current.length > 0) segments.push(current);

    const latest = count > 0 ? s.data[count - 1] : null;
    const gradId = `grad-${uid}-${sIdx}`;
    return { ...s, segments, latest, gradId };
  });

  return (
    <div className="glass-tile rounded-2xl p-3.5 flex flex-col gap-2">
      <div className="flex items-start justify-between gap-2">
        <div className="min-w-0">
          <div className="text-[13px] font-semibold tracking-tight truncate">{title}</div>
          {subtitle && <div className="text-[11px] opacity-55 truncate">{subtitle}</div>}
        </div>
        <div className="flex items-center gap-2.5 shrink-0">
          {rendered.map((r) => (
            <div key={r.name} className="flex items-center gap-1.5 text-[11px] font-mono tabular-nums">
              <span className="w-2 h-2 rounded-full" style={{ backgroundColor: r.color }} />
              <span className="opacity-70">{r.name}</span>
              <span className="font-semibold" style={{ color: r.color }}>
                {r.latest !== null ? `${r.latest.toFixed(1)}${unit}` : "N/A"}
              </span>
            </div>
          ))}
        </div>
      </div>

      <div
        ref={containerRef}
        className="relative rounded-xl overflow-hidden bg-slate-900/[0.04] dark:bg-black/30 border border-slate-900/10 dark:border-white/[0.06]"
      >
        <svg viewBox={`0 0 ${viewW} ${viewH}`} className="w-full block" style={{ height }}>
          <defs>
            {rendered.map((r) => (
              <linearGradient key={r.gradId} id={r.gradId} x1="0" y1="0" x2="0" y2="1">
                <stop offset="0%" stopColor={r.color} stopOpacity="0.34" />
                <stop offset="100%" stopColor={r.color} stopOpacity="0.01" />
              </linearGradient>
            ))}
          </defs>

          {[0.25, 0.5, 0.75].map((f) => {
            const y = padTop + plotH * (1 - f);
            return (
              <line
                key={f}
                x1={0}
                y1={y}
                x2={viewW}
                y2={y}
                stroke="currentColor"
                strokeOpacity={0.09}
                strokeDasharray="3 4"
              />
            );
          })}

          {rendered.map((r) =>
            r.segments.map((pts, segIdx) => {
              if (pts.length === 1) {
                return (
                  <circle
                    key={`${r.name}-${segIdx}`}
                    cx={pts[0].x}
                    cy={pts[0].y}
                    r={3}
                    fill={r.color}
                  />
                );
              }
              const linePath = pts
                .map((p, i) => `${i === 0 ? "M" : "L"}${p.x.toFixed(1)},${p.y.toFixed(1)}`)
                .join(" ");
              const areaPath = `${linePath} L${pts[pts.length - 1].x.toFixed(1)},${viewH} L${pts[0].x.toFixed(1)},${viewH} Z`;
              const lastPt = pts[pts.length - 1];
              return (
                <g key={`${r.name}-${segIdx}`}>
                  <path d={areaPath} fill={`url(#${r.gradId})`} />
                  <path
                    d={linePath}
                    fill="none"
                    stroke={r.color}
                    strokeWidth={2.2}
                    strokeLinejoin="round"
                    strokeLinecap="round"
                  />
                  <circle
                    cx={lastPt.x}
                    cy={lastPt.y}
                    r={3.2}
                    fill={r.color}
                    style={{ filter: `drop-shadow(0 0 5px ${r.color})` }}
                  />
                </g>
              );
            })
          )}
        </svg>

        <span className="absolute top-1.5 left-2 text-[9.5px] font-mono opacity-45 pointer-events-none">
          {safeMax.toFixed(0)}
          {unit}
        </span>

        {!hasAnyData && (
          <div className="absolute inset-0 flex items-center justify-center text-xs opacity-45">
            No sensor telemetry available
          </div>
        )}
      </div>
    </div>
  );
};
