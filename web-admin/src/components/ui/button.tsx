import { Button as GlassButton, Glass } from 'glisse';
import {
  cloneElement,
  forwardRef,
  isValidElement,
  type ButtonHTMLAttributes,
  type ReactElement,
  type ReactNode,
} from 'react';
import { cn } from '@/lib/utils';

export type ButtonVariant = 'default' | 'secondary' | 'outline' | 'ghost' | 'danger';
export type ButtonSize = 'default' | 'sm' | 'lg' | 'icon';

export interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: ButtonVariant;
  size?: ButtonSize;
  icon?: ReactNode;
  loading?: boolean;
  asChild?: boolean;
}

const GLASS_SIZE: Record<ButtonSize, 'sm' | 'md' | 'lg'> = {
  sm: 'md',
  default: 'lg',
  lg: 'lg',
  icon: 'md',
};

interface LinkLikeProps {
  className?: string;
  children?: ReactNode;
}

export const Button = forwardRef<HTMLButtonElement, ButtonProps>(function Button(
  { variant = 'default', size = 'default', icon, loading, asChild = false, className, children, ...props },
  ref,
) {
  const glassSize = GLASS_SIZE[size];
  const filled = variant === 'default';
  const destructive = variant === 'danger';

  if (asChild && isValidElement(children)) {
    const child = children as ReactElement<LinkLikeProps>;
    return cloneElement(child, {
      className: cn('xb-glass-link', child.props.className, className),
      'data-size': glassSize,
      'data-variant': filled ? 'filled' : destructive ? 'destructive' : 'glass',
      children: (
        <Glass
          interactive
          tint={filled ? 'var(--lg-fill)' : destructive ? 'var(--lg-destructive)' : undefined}
        >
          {icon}
          {child.props.children}
        </Glass>
      ),
    } as LinkLikeProps);
  }

  const iconOnly = size === 'icon';
  return (
    <GlassButton
      ref={ref}
      variant={filled ? 'filled' : 'glass'}
      destructive={destructive}
      size={glassSize}
      loading={loading}
      icon={iconOnly ? (icon ?? children) : icon}
      className={className}
      {...props}
    >
      {iconOnly ? undefined : children}
    </GlassButton>
  );
});
