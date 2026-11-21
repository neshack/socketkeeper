import type { ReactNode } from "react";

interface IconProps {
  name: "copy" | "check" | "plus" | "key" | "lock" | "close" | "loader" | "arrow";
  size?: number;
}

const paths: Record<IconProps["name"], ReactNode> = {
  copy: (
    <>
      <rect x="5.5" y="5.5" width="9" height="9" rx="1.2" />
      <path d="M10.5 5.5V4.2A1.2 1.2 0 0 0 9.3 3H4.2A1.2 1.2 0 0 0 3 4.2v5.1a1.2 1.2 0 0 0 1.2 1.2h1.3" />
    </>
  ),
  check: <path d="M3.5 8.4 6.6 11.5 12.5 5" />,
  plus: (
    <>
      <path d="M8 3.5v9" />
      <path d="M3.5 8h9" />
    </>
  ),
  key: (
    <>
      <circle cx="5.6" cy="10.4" r="2.6" />
      <path d="m7.6 8.4 5-5" />
      <path d="m10.4 3.6 2 2" />
    </>
  ),
  lock: (
    <>
      <rect x="3.5" y="7" width="9" height="6.5" rx="1.1" />
      <path d="M5.6 7V5.4a2.4 2.4 0 0 1 4.8 0V7" />
    </>
  ),
  close: (
    <>
      <path d="m4 4 8 8" />
      <path d="m12 4-8 8" />
    </>
  ),
  loader: <path d="M8 2.5a5.5 5.5 0 1 1-5.5 5.5" />,
  arrow: (
    <>
      <path d="M3 8h10" />
      <path d="m9.4 4.4 3.6 3.6-3.6 3.6" />
    </>
  ),
};

export function Icon({ name, size = 16 }: IconProps) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.4"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
      className={name === "loader" ? "spin" : undefined}
    >
      {paths[name]}
    </svg>
  );
}
