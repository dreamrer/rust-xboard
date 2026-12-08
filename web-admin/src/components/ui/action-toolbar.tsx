import { Toolbar, type ToolbarItem } from 'glisse';

interface ActionToolbarProps {
  label: string;
  items: ToolbarItem[];
}

export function ActionToolbar({ label, items }: ActionToolbarProps) {
  return <Toolbar aria-label={label} className="xb-action-toolbar inline-flex" items={[items]} />;
}
