import {
  Modal as GlassModal,
  ModalClose,
  Sheet as GlassSheet,
} from 'glisse';
import {
  Children,
  isValidElement,
  type ComponentPropsWithoutRef,
  type CSSProperties,
  type HTMLAttributes,
  type ReactElement,
  type ReactNode,
} from 'react';
import { cn } from '@/lib/utils';

export interface DialogProps extends ComponentPropsWithoutRef<typeof GlassModal> {
  children: ReactNode;
}

function textFromNode(node: ReactNode): string {
  if (typeof node === 'string' || typeof node === 'number') return String(node);
  if (Array.isArray(node)) return node.map(textFromNode).join('');
  if (!isValidElement(node)) return '';
  const element = node as ReactElement<{ children?: ReactNode }>;
  return textFromNode(element.props.children);
}

function widthFromClass(className = ''): string {
  if (className.includes('max-w-4xl')) return '56rem';
  if (className.includes('max-w-3xl')) return '48rem';
  if (className.includes('max-w-2xl')) return '42rem';
  if (className.includes('max-w-xl')) return '36rem';
  if (className.includes('max-w-lg')) return '32rem';
  if (className.includes('max-w-md')) return '28rem';
  return '32rem';
}

export function Dialog({ children, ...props }: DialogProps) {
  const content = Children.toArray(children)[0] as ReactElement<{ className?: string }> | undefined;
  const drawer = content?.type === DrawerContent;
  const title = textFromNode(content) || '对话框';
  if (drawer) {
    return (
      <GlassSheet
        {...props}
        title={title}
        closeButton
        snapPoints={[0.9]}
      >
        {content}
      </GlassSheet>
    );
  }
  return (
    <GlassModal
      {...props}
      title={title}
      style={{
        ...(props.style as CSSProperties | undefined),
        '--lg-modal-width': widthFromClass(content?.props.className),
      } as CSSProperties}
    >
      {content}
    </GlassModal>
  );
}

export const DialogClose = ModalClose;
export const DialogTrigger = ({ children }: { children: ReactNode }) => children;

export function DialogContent({ children, className: _className }: { children: ReactNode; className?: string }) {
  return children;
}

export function DrawerContent({ children, className: _className }: { children: ReactNode; className?: string }) {
  return children;
}

export function DialogHeader({ className, ...props }: HTMLAttributes<HTMLDivElement>) {
  return <div className={cn('mb-4 flex flex-col gap-1 text-left', className)} {...props} />;
}

export function DialogTitle(_props: HTMLAttributes<HTMLHeadingElement>) {
  return null;
}

export function DialogDescription({ className, ...props }: HTMLAttributes<HTMLParagraphElement>) {
  return <p className={cn('text-sm text-secondary', className)} {...props} />;
}
