import { SegmentedControl } from '@/components/ui/controls';

export const REASONING_EFFORT_LEVELS = ['low', 'medium', 'high'] as const;
export type ReasoningEffort = (typeof REASONING_EFFORT_LEVELS)[number];

export const REASONING_EFFORT_LABELS: Record<ReasoningEffort, string> = {
  low: 'Low',
  medium: 'Medium',
  high: 'High',
};

const EFFORT_ITEMS = REASONING_EFFORT_LEVELS.map((value) => ({
  value,
  label: REASONING_EFFORT_LABELS[value],
}));

interface ReasoningEffortSliderProps {
  value: ReasoningEffort;
  onChange: (value: ReasoningEffort) => void;
  label: string;
  disabled?: boolean;
}

export function ReasoningEffortSlider({ value, onChange, label, disabled }: ReasoningEffortSliderProps) {
  return (
    <fieldset disabled={disabled} className="m-0 flex min-w-0 justify-center border-0 p-0 disabled:pointer-events-none disabled:opacity-60">
      <SegmentedControl
        aria-label={label}
        items={EFFORT_ITEMS}
        value={value}
        onValueChange={(next) => {
          const effort = REASONING_EFFORT_LEVELS.find((level) => level === next);
          if (effort && !disabled) onChange(effort);
        }}
      />
    </fieldset>
  );
}
