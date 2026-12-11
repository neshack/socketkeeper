import type { ReactNode } from "react";

export type IconName =
  | "copy"
  | "check"
  | "plus"
  | "key"
  | "lock"
  | "close"
  | "loader"
  | "arrow"
  | "sun"
  | "moon"
  | "monitor"
  | "settings"
  | "chevronDown"
  | "chevronRight"
  | "sidebar"
  | "search"
  | "shield"
  | "power"
  | "terminal"
  | "download"
  | "trash"
  | "refresh"
  | "bolt"
  | "activity";

interface IconProps {
  name: IconName;
  size?: number;
}

const paths: Record<IconName, ReactNode> = {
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
  sun: (
    <>
      <circle cx="8" cy="8" r="2.8" />
      <path d="M8 2v1.4M8 12.6V14M2 8h1.4M12.6 8H14M3.8 3.8l1 1M11.2 11.2l1 1M12.2 3.8l-1 1M4.8 11.2l-1 1" />
    </>
  ),
  moon: <path d="M12.6 10.2A5.2 5.2 0 0 1 5.8 3.4a5.4 5.4 0 1 0 6.8 6.8Z" />,
  monitor: (
    <>
      <rect x="2.2" y="3" width="11.6" height="8" rx="1.1" />
      <path d="M5.5 13.5h5M8 11v2.5" />
    </>
  ),
  settings: (
    <>
      <circle cx="8" cy="8" r="2.2" />
      <path d="M8 2.2v1.3M8 12.5v1.3M2.2 8h1.3M12.5 8h1.3M3.9 3.9l.9.9M11.2 11.2l.9.9M12.1 3.9l-.9.9M4.8 11.2l-.9.9" />
    </>
  ),
  chevronDown: <path d="m4.2 6.2 3.8 3.8 3.8-3.8" />,
  chevronRight: <path d="m6.2 4.2 3.8 3.8-3.8 3.8" />,
  sidebar: (
    <>
      <rect x="2.3" y="3" width="11.4" height="10" rx="1.1" />
      <path d="M6.2 3v10" />
    </>
  ),
  search: (
    <>
      <circle cx="7.1" cy="7.1" r="3.9" />
      <path d="m10.1 10.1 3.1 3.1" />
    </>
  ),
  shield: (
    <>
      <path d="M8 2.4 13 4.3v3.8c0 3-2.1 5-5 5.8-2.9-.8-5-2.8-5-5.8V4.3L8 2.4Z" />
      <path d="M5.8 8.2 7.3 9.7 10.4 6.6" />
    </>
  ),
  power: (
    <>
      <path d="M8 2.5v5.2" />
      <path d="M4.8 4.4a5.2 5.2 0 1 0 6.4 0" />
    </>
  ),
  terminal: (
    <>
      <rect x="2.3" y="3" width="11.4" height="10" rx="1.1" />
      <path d="m4.8 6.4 2 1.6-2 1.6M8.2 9.6h3" />
    </>
  ),
  download: (
    <>
      <path d="M8 2.6v7.4" />
      <path d="m5.1 7.4 2.9 2.9 2.9-2.9" />
      <path d="M3.2 12.8h9.6" />
    </>
  ),
  trash: (
    <>
      <path d="M3.2 4.6h9.6" />
      <path d="M6.2 4.6V3.2h3.6v1.4" />
      <path d="M4.6 4.6l.6 8.2h5.6l.6-8.2" />
    </>
  ),
  refresh: (
    <>
      <path d="M13 4.5v3.2H9.8" />
      <path d="M3 11.5V8.3h3.2" />
      <path d="M12.5 7.4A4.8 4.8 0 0 0 4.2 5M3.5 8.6a4.8 4.8 0 0 0 8.3 2.4" />
    </>
  ),
  bolt: <path d="M8.8 2.2 4.2 8.6h3.6l-.6 5.2 4.6-6.4H8.2l.6-5.2Z" />,
  activity: <path d="M2 8h3l1.8-4.5L9.5 12 11.4 8H14" />,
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
