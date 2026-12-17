import React from "react";

interface RingGaugeProps {
  value: number; // 0..100
  label: string;
  sublabel?: string;
  color: string;
  size?: number;
  strokeWidth?: number;
}

export const RingGauge: React.FC<RingGaugeProps> = ({
  value,
  label,
  sublabel,
  color,
  size = 64,
  strokeWidth = 6,
}) => {
  const clamped = Math.max(0, Math.min(100, Number.isFinite(value) ? value : 0));
  const radius = (size - strokeWidth) / 2;
  const circumference = 2 * Math.PI * radius;
  const offset = circumference - (clamped / 100) * circumference;

  return (
    <div className="relative inline-flex items-center justify-center shrink-0" style={{ width: size, height: size }}>
      <svg width={size} height={size} className="-rotate-90">
        <circle
          cx={size / 2}
          cy={size / 2}
          r={radius}
          fill="none"
          stroke="currentColor"
          strokeWidth={strokeWidth}
          className="opacity-15"
        />
        <circle
          cx={size / 2}
          cy={size / 2}
          r={radius}
          fill="none"
          stroke={color}
          strokeWidth={strokeWidth}
          strokeLinecap="round"
          strokeDasharray={circumference}
          strokeDashoffset={offset}
          style={{
            transition: "stroke-dashoffset 0.45s cubic-bezier(0.22, 1, 0.36, 1), stroke 0.3s ease",
            filter: `drop-shadow(0 0 6px ${color}55)`,
          }}
        />
      </svg>
      <div className="absolute inset-0 flex flex-col items-center justify-center text-center leading-none">
        <span className="text-xs font-semibold tabular-nums">{label}</span>
        {sublabel && <span className="text-[9px] opacity-60 mt-0.5 tabular-nums">{sublabel}</span>}
      </div>
    </div>
  );
};
