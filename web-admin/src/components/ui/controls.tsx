import {
  Checkbox as GlassCheckbox,
  Glass,
  Progress as GlassProgress,
  SegmentedControl as GlassSegmentedControl,
  Select as GlassSelect,
  Switch as GlassSwitch,
} from 'glisse';
import {
  Children,
  createContext,
  isValidElement,
  useContext,
  useState,
  type ComponentPropsWithoutRef,
  type CSSProperties,
  type HTMLAttributes,
  type ReactElement,
  type ReactNode,
} from 'react';
import { cn } from '@/lib/utils';

export const Switch = GlassSwitch;
export const Checkbox = GlassCheckbox;

export type ProgressTone = 'brand' | 'warning' | 'danger' | 'success';
const TONE_FILL: Record<ProgressTone, string> = {
  brand: 'var(--brand)',
  warning: 'var(--warning)',
  danger: 'var(--danger)',
  success: 'var(--success)',
};

export function Progress({
  value = 0,
  tone = 'brand',
  className,
  style,
  ...props
}: Omit<ComponentPropsWithoutRef<typeof GlassProgress>, 'value' | 'max'> & {
  value?: number;
  tone?: ProgressTone;
}) {
  const clamped = Math.max(0, Math.min(100, value));
  return (
    <GlassProgress
      className={cn('xb-field', className)}
      value={clamped}
      max={100}
      style={{ ...style, '--lg-fill': TONE_FILL[tone] } as CSSProperties}
      {...props}
    />
  );
}

interface TabItem {
  value: string;
  label: string;
  disabled?: boolean;
}

interface TabsContextValue {
  value: string;
  items: TabItem[];
  onValueChange: (next: string) => void;
}

const TabsContext = createContext<TabsContextValue | null>(null);

export interface TabsProps extends HTMLAttributes<HTMLDivElement> {
  value?: string;
  defaultValue?: string;
  onValueChange?: (next: string) => void;
}

export function Tabs({
  value,
  defaultValue,
  onValueChange,
  children,
  ...props
}: TabsProps) {
  const list = Children.toArray(children).find(
    (child): child is ReactElement<TabsListProps> => isValidElement(child) && child.type === TabsList,
  );
  const items = list
    ? Children.toArray(list.props.children).flatMap((child): TabItem[] => {
        if (!isValidElement(child) || child.type !== TabsTrigger) return [];
        const trigger = child as ReactElement<TabsTriggerProps>;
        return [{ value: trigger.props.value, label: trigger.props.children, disabled: trigger.props.disabled }];
      })
    : [];
  const [internalValue, setInternalValue] = useState(defaultValue ?? items[0]?.value ?? '');
  const selected = value ?? internalValue;
  return (
    <TabsContext.Provider
      value={{
        value: selected,
        items,
        onValueChange: (next) => {
          if (value === undefined) setInternalValue(next);
          onValueChange?.(next);
        },
      }}
    >
      <div {...props}>{children}</div>
    </TabsContext.Provider>
  );
}

export interface TabsListProps extends HTMLAttributes<HTMLDivElement> {}

export function TabsList({ className, children: _children, 'aria-label': label = '设置分区', ...props }: TabsListProps) {
  const context = useContext(TabsContext);
  if (!context) return null;

  return (
    <div {...props} className={cn('xb-tabs-list', className)} data-many={context.items.length > 2 ? '' : undefined}>
      <GlassSegmentedControl
        aria-label={label}
        className="xb-tabs-segments"
        items={context.items}
        value={context.value}
        onValueChange={context.onValueChange}
      />
      <GlassSelect
        aria-label={label}
        className="xb-tabs-select"
        items={context.items}
        value={context.value}
        onValueChange={context.onValueChange}
      />
    </div>
  );
}

export interface TabsTriggerProps extends Omit<HTMLAttributes<HTMLDivElement>, 'children'> {
  value: string;
  children: string;
  disabled?: boolean;
}

export function TabsTrigger(_props: TabsTriggerProps) {
  return null;
}

export interface TabsContentProps extends HTMLAttributes<HTMLDivElement> {
  value: string;
}

export function TabsContent({ value, ...props }: TabsContentProps) {
  const context = useContext(TabsContext);
  if (!context || context.value !== value) return null;
  return <Glass variant="regular" {...props} />;
}

export interface SegmentedItem<T extends string> {
  value: T;
  label: ReactNode;
  disabled?: boolean;
}

export function SegmentedControl<T extends string>({
  items,
  value,
  onValueChange,
  ...props
}: Omit<ComponentPropsWithoutRef<typeof GlassSegmentedControl>, 'items' | 'value' | 'defaultValue' | 'onValueChange'> & {
  items: readonly SegmentedItem<T>[];
  value: T;
  onValueChange: (next: T) => void;
}) {
  return (
    <GlassSegmentedControl
      {...props}
      items={items.map((item) => ({ value: item.value, label: item.label, disabled: item.disabled }))}
      value={value}
      onValueChange={(next) => {
        const hit = items.find((item) => item.value === next);
        if (hit) onValueChange(hit.value);
      }}
    />
  );
}

export function Card({ className, variant = 'regular', ...props }: ComponentPropsWithoutRef<typeof Glass>) {
  return <Glass variant={variant} className={cn('xb-card', className)} {...props} />;
}
