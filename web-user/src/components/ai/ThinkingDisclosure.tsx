import { Button, Glass } from 'glisse';
import { ChevronRight } from 'lucide-react';
import { useId, useState } from 'react';

interface ThinkingDisclosureProps {
  content: string;
  isStreaming: boolean;
  thinkingLabel: string;
  thoughtLabel: string;
}

export function ThinkingDisclosure({
  content,
  isStreaming,
  thinkingLabel,
  thoughtLabel,
}: ThinkingDisclosureProps) {
  const [userExpanded, setUserExpanded] = useState<boolean | null>(null);
  const panelId = useId();
  const expanded = userExpanded ?? isStreaming;
  const hasContent = Boolean(content.trim());

  if (!hasContent && !isStreaming) {
    return null;
  }

  return (
    <div className="mb-3">
      <Button
        type="button"
        size="sm"
        onClick={() => setUserExpanded(!expanded)}
        aria-expanded={expanded}
        aria-controls={panelId}
        icon={<ChevronRight aria-hidden="true" className={expanded ? 'rotate-90' : undefined} />}
      >
        {isStreaming ? thinkingLabel : thoughtLabel}
      </Button>

      <div id={panelId} hidden={!expanded || !hasContent}>
        {expanded && hasContent && (
          <Glass variant="regular" className="mt-2 rounded-2xl px-4 py-3 text-[13px] leading-6 wrap-anywhere whitespace-pre-wrap text-[var(--ai-secondary)]">
            {content}
          </Glass>
        )}
      </div>
    </div>
  );
}
