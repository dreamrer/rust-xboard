import { Spinner } from 'glisse';

/** Full-screen fallback shown while a lazy route chunk loads. */
export function RoutePending() {
  return (
    <div className="flex min-h-dvh items-center justify-center bg-background text-foreground">
      <Spinner size="lg" aria-label="Loading" />
    </div>
  );
}
