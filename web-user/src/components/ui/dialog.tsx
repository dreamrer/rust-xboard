import { Dialog as GlassDialog, Modal as GlassModal } from 'glisse';
import type { ComponentPropsWithoutRef, CSSProperties } from 'react';

/**
 * Overlays are Glisse's native `<dialog>`s, opened in the top layer: never give them a z-index or
 * wrap them in a portal.
 *
 * - `ConfirmDialog`: asks or says one thing (`title`, `description`, `actions`).
 * - `Modal`: a form or panel (`title`, `footer`, children scroll in its body). `width` picks the
 *   panel width through Glisse's `--lg-modal-width`.
 */
export const ConfirmDialog = GlassDialog;

export type ModalWidth = 'sm' | 'md' | 'lg' | 'xl';

const MODAL_WIDTH: Record<ModalWidth, string> = {
  sm: '24rem',
  md: '28rem',
  lg: '32rem',
  xl: '40rem',
};

export function Modal({
  width = 'md',
  style,
  ...props
}: ComponentPropsWithoutRef<typeof GlassModal> & { width?: ModalWidth }) {
  return (
    <GlassModal
      style={{ ...style, '--lg-modal-width': MODAL_WIDTH[width] } as CSSProperties}
      {...props}
    />
  );
}

export { ModalBody, ModalClose, ModalFooter, ModalHeader, ModalTitle } from 'glisse';
