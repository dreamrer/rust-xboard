import { useRouterState } from '@tanstack/react-router';
import { useLayoutEffect, useMemo } from 'react';
import { useTheme } from '@/providers/theme';

const PALETTES = {
  light: {
    base: '#eef3fa',
    blobs: [
      ['14%', '10%', '58%', '#60a5fa', 0.5],
      ['88%', '14%', '52%', '#818cf8', 0.4],
      ['74%', '96%', '62%', '#f0abfc', 0.3],
      ['10%', '88%', '50%', '#5eead4', 0.32],
      ['50%', '50%', '38%', '#bae6fd', 0.38],
    ],
  },
  dark: {
    base: '#060a14',
    blobs: [
      ['12%', '8%', '58%', '#2563eb', 0.48],
      ['90%', '16%', '52%', '#6366f1', 0.42],
      ['72%', '98%', '62%', '#a855f7', 0.24],
      ['8%', '90%', '50%', '#0d9488', 0.24],
      ['52%', '48%', '40%', '#1e3a8a', 0.38],
    ],
  },
} as const;

function auroraDataUrl(mode: 'light' | 'dark'): string {
  const { base, blobs } = PALETTES[mode];
  const gradients = blobs
    .map(
      ([cx, cy, r, color, opacity], index) =>
        `<radialGradient id="g${index}" cx="${cx}" cy="${cy}" r="${r}">` +
        `<stop offset="0" stop-color="${color}" stop-opacity="${opacity}"/>` +
        `<stop offset="1" stop-color="${color}" stop-opacity="0"/></radialGradient>`,
    )
    .join('');
  const layers = blobs
    .map((_, index) => `<rect width="1600" height="1000" fill="url(#g${index})"/>`)
    .join('');
  const svg =
    `<svg xmlns="http://www.w3.org/2000/svg" width="1600" height="1000" viewBox="0 0 1600 1000" preserveAspectRatio="xMidYMid slice">` +
    `<defs>${gradients}</defs><rect width="1600" height="1000" fill="${base}"/>${layers}</svg>`;
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
}

export function AppBackdrop() {
  const { theme } = useTheme();
  const isDashboard = useRouterState({
    select: (state) => state.location.pathname.endsWith('/dashboard'),
  });
  const src = useMemo(() => auroraDataUrl(theme), [theme]);
  useLayoutEffect(() => {
    const root = document.documentElement;
    if (isDashboard) root.setAttribute('data-glisse-renderer', 'svg');
    else root.removeAttribute('data-glisse-renderer');
    return () => root.removeAttribute('data-glisse-renderer');
  }, [isDashboard]);
  return <img data-glisse-backdrop="" src={src} alt="" aria-hidden="true" className="xb-backdrop" />;
}
