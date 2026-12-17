import type { ReactNode } from 'react';

const paths = {
  grid: <><rect x="3.5" y="3.5" width="6" height="6" rx="1.2"/><rect x="14.5" y="3.5" width="6" height="6" rx="1.2"/><rect x="3.5" y="14.5" width="6" height="6" rx="1.2"/><rect x="14.5" y="14.5" width="6" height="6" rx="1.2"/></>,
  folder: <path d="M3 7.5A2 2 0 0 1 5 5.5h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>,
  search: <><circle cx="10.7" cy="10.7" r="5.7"/><path d="m15 15 4.5 4.5"/></>,
  refresh: <><path d="M20 11.5a8 8 0 1 0-2.3 6"/><path d="M20.5 5.8v6H15"/></>,
  plus: <path d="M12 5v14M5 12h14"/>,
  grip: <path d="M9 5h.1M15 5h.1M9 12h.1M15 12h.1M9 19h.1M15 19h.1" strokeWidth="3.5"/>,
  right: <path d="m9 6 6 6-6 6"/>,
  down: <path d="m6 9 6 6 6-6"/>,
  close: <path d="m6 6 12 12M18 6 6 18"/>,
  trash: <path d="M3 6h18M9 6V3h6v3M5 6l1 15h12l1-15M10 10v7m4-7v7"/>,
  sliders: <><path d="M4 7h16M4 17h16"/><circle cx="9" cy="7" r="2.3" fill="currentColor"/><circle cx="15" cy="17" r="2.3" fill="currentColor"/></>,
  download: <path d="M12 4v10m-4-4 4 4 4-4M5 16v4h14v-4"/>,
  codex: <><path d="m6 8 4 4-4 4m7 0h5"/><rect x="3" y="4.5" width="18" height="15" rx="4"/></>,
  claude: <path d="M12 3.5v17M7 5l10 14M4 8l16 8M3.5 12h17M4 16l16-8M7 19 17 5"/>,
  agy: <path d="M3 18c5 0 5-12 9-12s4 12 9 12M9 15l3-3 3 3"/>,
  cursor: <path d="m4 4 16 7-7 2-2 7zM13 13l6 6"/>,
  edit: <path d="m14.5 6.5 3 3M5 19l4-.8 10-10a1.9 1.9 0 0 0-2.7-2.7l-10 10z"/>,
  clock: <><circle cx="12" cy="12" r="8"/><path d="M12 8v4l3 2"/></>,
  check: <path d="m5 12 4 4L19 6"/>,
} satisfies Record<string, ReactNode>;

export function Icon({ name, size = 18 }: { name: keyof typeof paths; size?: number }) {
  return <svg aria-hidden="true" width={size} height={size} viewBox="0 0 24 24" fill="none"
    stroke="currentColor" strokeWidth="1.65" strokeLinecap="round" strokeLinejoin="round">{paths[name]}</svg>;
}
