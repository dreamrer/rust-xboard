import { Combobox as GlassSelect, Glass, Input as GlassInput, SearchField as GlassSearchField } from 'glisse';
import {
  Children,
  forwardRef,
  isValidElement,
  type ChangeEvent,
  type ChangeEventHandler,
  type ComponentPropsWithoutRef,
  type ReactElement,
  type ReactNode,
  type TextareaHTMLAttributes,
} from 'react';
import {
  Controller,
  type Control,
  type FieldPath,
  type FieldValues,
} from 'react-hook-form';
import { cn } from '@/lib/utils';

function legacyChangeEvent<T>(
  value: string,
  metadata: { name?: string; id?: string; type?: string; checked?: boolean },
): ChangeEvent<T> {
  const target = { ...metadata, value } as T;
  return {
    target,
    currentTarget: target,
    type: 'change',
    bubbles: true,
    cancelable: false,
    defaultPrevented: false,
    isTrusted: false,
    preventDefault: () => undefined,
    stopPropagation: () => undefined,
    nativeEvent: new Event('change'),
    isDefaultPrevented: () => false,
    isPropagationStopped: () => false,
    persist: () => undefined,
    timeStamp: Date.now(),
  } as ChangeEvent<T>;
}

function optionText(node: ReactNode): string {
  return Children.toArray(node).map((child) => {
    if (typeof child === 'string' || typeof child === 'number' || typeof child === 'bigint') {
      return String(child);
    }
    if (isValidElement<{ children?: ReactNode }>(child)) {
      return optionText(child.props.children);
    }
    return '';
  }).join('');
}

export type InputProps = Omit<ComponentPropsWithoutRef<typeof GlassInput>, 'value' | 'defaultValue'> & {
  value?: string | number;
  defaultValue?: string | number;
  onChange?: ChangeEventHandler<HTMLInputElement>;
};

export const Input = forwardRef<HTMLInputElement, InputProps>(function Input(
  { className, onChange, onValueChange, value, defaultValue, ...props },
  ref,
) {
  return (
    <GlassInput
      ref={ref}
      className={cn('xb-field', className)}
      value={value === undefined ? undefined : String(value)}
      defaultValue={defaultValue === undefined ? undefined : String(defaultValue)}
      onValueChange={(next) => {
        onValueChange?.(next);
        onChange?.(legacyChangeEvent<HTMLInputElement>(next, {
          name: props.name,
          id: props.id,
          type: props.type,
          checked: props.checked,
        }));
      }}
      {...props}
    />
  );
});

export type SearchFieldProps = ComponentPropsWithoutRef<typeof GlassSearchField>;

export const SearchField = forwardRef<HTMLInputElement, SearchFieldProps>(function SearchField(
  { className, ...props },
  ref,
) {
  return <GlassSearchField ref={ref} className={cn('xb-field', className)} {...props} />;
});

export type SelectProps = Omit<ComponentPropsWithoutRef<typeof GlassSelect>, 'items'> & {
  items?: ComponentPropsWithoutRef<typeof GlassSelect>['items'];
  onChange?: ChangeEventHandler<HTMLSelectElement>;
};

export const Select = forwardRef<HTMLInputElement, SelectProps>(function Select(
  { className, children, onChange, onValueChange, items, ...props },
  ref,
) {
  const optionItems = items ?? Children.toArray(children).flatMap((child) => {
    if (!isValidElement(child)) return [];
    const option = child as ReactElement<{ value?: string | number; children?: ReactNode; disabled?: boolean }>;
    const label = optionText(option.props.children);
    return [{
      value: String(option.props.value ?? label),
      label,
      disabled: option.props.disabled,
    }];
  });
  return (
    <GlassSelect
      ref={ref}
      className={cn('xb-field', className)}
      items={optionItems}
      empty="无匹配选项"
      onValueChange={(next) => {
        onValueChange?.(next);
        onChange?.(legacyChangeEvent<HTMLSelectElement>(next ?? '', {
          name: props.name,
          id: props.id,
          type: 'select-one',
        }));
      }}
      {...props}
    />
  );
});

export type FormSelectProps<T extends FieldValues> = Omit<
  SelectProps,
  'name' | 'value' | 'defaultValue' | 'onChange'
> & {
  control: Control<T>;
  name: FieldPath<T>;
};

export function FormSelect<T extends FieldValues>({
  control,
  name,
  onValueChange,
  ...props
}: FormSelectProps<T>) {
  return (
    <Controller
      control={control}
      name={name}
      disabled={props.disabled}
      render={({ field }) => (
        <Select
          {...props}
          ref={field.ref}
          name={field.name}
          value={field.value == null ? null : String(field.value)}
          onValueChange={(next) => {
            field.onChange(next ?? '');
            onValueChange?.(next);
          }}
          onBlur={field.onBlur}
        />
      )}
    />
  );
}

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
