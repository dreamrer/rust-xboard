import { Combobox as GlassSelect, Glass, Input as GlassInput, SearchField as GlassSearchField } from 'glisse';
import {
  forwardRef,
  type ComponentPropsWithoutRef,
  type TextareaHTMLAttributes,
} from 'react';
import { cn } from '@/lib/utils';

/**
 * Glisse text field. Note there is no `onChange`: use `onValueChange(value)`, which receives the
 * new string rather than an event. `xb-field` lets it fill its container (Glisse caps it at 360px).
 */
export type InputProps = ComponentPropsWithoutRef<typeof GlassInput>;

export const Input = forwardRef<HTMLInputElement, InputProps>(function Input(
  { className, ...props },
  ref,
) {
  return <GlassInput ref={ref} className={cn('xb-field', className)} {...props} />;
});

export type SearchFieldProps = ComponentPropsWithoutRef<typeof GlassSearchField>;

export const SearchField = forwardRef<HTMLInputElement, SearchFieldProps>(function SearchField(
  { className, ...props },
  ref,
) {
  return <GlassSearchField ref={ref} className={cn('xb-field', className)} {...props} />;
});

/** Glisse Combobox with a glass option panel. Options go in `items`; use `onValueChange`. */
export type SelectProps = ComponentPropsWithoutRef<typeof GlassSelect>;

export const Select = forwardRef<HTMLInputElement, SelectProps>(function Select(
  { className, ...props },
  ref,
) {
  return <GlassSelect ref={ref} className={cn('xb-field', className)} {...props} />;
});

/**
 * Glisse has no textarea, so the native element sits on a pane of regular glass.
 * `className` styles the textarea itself; `containerClassName` places the glass.
 */
export interface TextareaProps extends TextareaHTMLAttributes<HTMLTextAreaElement> {
  containerClassName?: string;
}

export const Textarea = forwardRef<HTMLTextAreaElement, TextareaProps>(function Textarea(
  { className, containerClassName, ...props },
  ref,
) {
  return (
    <Glass variant="regular" className={cn('xb-textarea', containerClassName)}>
      <textarea ref={ref} className={className} {...props} />
    </Glass>
  );
});
