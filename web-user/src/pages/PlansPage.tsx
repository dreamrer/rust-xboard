import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useNavigate } from '@tanstack/react-router';
import { Check, Tag } from 'lucide-react';
import { useMemo, useState } from 'react';
import ReactMarkdown from 'react-markdown';
import remarkGfm from 'remark-gfm';
import { ApiRequestError, apiClient, type Schemas, unwrapEnvelope } from '@/api/client';
import { Button } from '@/components/ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import {
  formatBytes,
  formatCents,
  PLAN_PERIOD_KEYS,
  type PlanPeriodKey,
} from '@/lib/format';
import { cn } from '@/lib/utils';
import { useI18n } from '@/providers/i18n';
import { useToast } from '@/providers/toast';

interface AvailablePeriod {
  key: PlanPeriodKey;
  priceCents: number;
}

function getAvailablePeriods(plan: Schemas['PublicPlanDto']): AvailablePeriod[] {
  const list: AvailablePeriod[] = [];
  for (const key of PLAN_PERIOD_KEYS) {
    const val = plan[key];
    if (typeof val === 'number' && val >= 0) {
      list.push({ key, priceCents: val });
    }
  }
  return list;
}

function formatPlanQuota(transferEnable: number): string {
  // Backend PublicPlanDto formats transfer_enable in GB (e.g. 100 => 100 GB).
  // Fallback to formatBytes if raw bytes are returned.
  if (transferEnable >= 1_048_576) {
    return formatBytes(transferEnable);
  }
  return `${transferEnable} GB`;
}

export function PlansPage() {
  const { t } = useI18n();
  const toast = useToast();
  const navigate = useNavigate();
  const queryClient = useQueryClient();

  const [selectedTag, setSelectedTag] = useState<string>('ALL');
  const [checkoutPlan, setCheckoutPlan] = useState<Schemas['PublicPlanDto'] | null>(null);
  const [selectedPeriod, setSelectedPeriod] = useState<PlanPeriodKey>('month_price');
  const [couponInput, setCouponInput] = useState('');
  const [appliedCoupon, setAppliedCoupon] = useState<Schemas['CouponDto'] | null>(null);

  const plansQuery = useQuery({
    queryKey: ['user', 'plans'],
    queryFn: async () => {
      const data = unwrapEnvelope(await apiClient.GET('/api/v1/user/plan/fetch'));
      return Array.isArray(data) ? data : [data];
    },
  });

  const commConfigQuery = useQuery({
    queryKey: ['user', 'comm', 'config'],
    queryFn: async () => unwrapEnvelope(await apiClient.GET('/api/v1/user/comm/config')),
    staleTime: 120_000,
  });

  const currencySymbol = commConfigQuery.data?.currency_symbol ?? '¥';
  const plans = useMemo(
    () => (plansQuery.data ?? []).filter((p) => p.show),
    [plansQuery.data],
  );

  const allTags = useMemo(() => {
    const set = new Set<string>();
    for (const plan of plans) {
      for (const tag of plan.tags) {
        if (tag.trim()) set.add(tag.trim());
      }
    }
    return Array.from(set);
  }, [plans]);

  const filteredPlans = useMemo(() => {
    if (selectedTag === 'ALL') return plans;
    return plans.filter((p) => p.tags.includes(selectedTag));
  }, [plans, selectedTag]);

  const openPlanCheckout = (plan: Schemas['PublicPlanDto']) => {
    const periods = getAvailablePeriods(plan);
    if (periods.length === 0) return;
    setCheckoutPlan(plan);
    setSelectedPeriod(periods[0]?.key ?? 'month_price');
    setCouponInput('');
    setAppliedCoupon(null);
  };

  const couponMutation = useMutation({
    mutationFn: async () => {
      if (!checkoutPlan || !couponInput.trim()) {
        throw new ApiRequestError('Invalid coupon');
      }
      return unwrapEnvelope(
        await apiClient.POST('/api/v1/user/coupon/check', {
          body: {
            code: couponInput.trim(),
            plan_id: checkoutPlan.id,
            period: selectedPeriod,
          },
        }),
      );
    },
    onSuccess: (coupon) => {
      setAppliedCoupon(coupon);
      toast.success(t('plan.couponApplied', { name: coupon.name }));
    },
    onError: (err) => {
      setAppliedCoupon(null);
      toast.error(err instanceof ApiRequestError ? t(err.message) : t('Invalid coupon'));
    },
  });

  const createOrderMutation = useMutation({
    mutationFn: async () => {
      if (!checkoutPlan) {
        throw new ApiRequestError('This subscription does not exist');
      }
      return unwrapEnvelope(
        await apiClient.POST('/api/v1/user/order/save', {
          body: {
            plan_id: checkoutPlan.id,
            period: selectedPeriod,
            coupon_code: appliedCoupon?.code ?? (couponInput.trim() || null),
          },
        }),
      );
    },
    onSuccess: (tradeNo) => {
      void queryClient.invalidateQueries({ queryKey: ['user', 'orders'] });
      void queryClient.invalidateQueries({ queryKey: ['user', 'stat'] });
      setCheckoutPlan(null);
      void navigate({ to: '/orders/$tradeNo', params: { tradeNo } });
    },
    onError: (err) => {
      toast.error(
        err instanceof ApiRequestError ? t(err.message) : t('Request failed, please try again later'),
      );
    },
  });

  const modalPeriods = checkoutPlan ? getAvailablePeriods(checkoutPlan) : [];
  const activePeriodObj =
    modalPeriods.find((p) => p.key === selectedPeriod) ?? modalPeriods[0] ?? null;
  const basePriceCents = activePeriodObj?.priceCents ?? 0;

  const discountCents = useMemo(() => {
    if (!appliedCoupon || basePriceCents <= 0) return 0;
    if (appliedCoupon.type === 1) {
      return Math.min(basePriceCents, appliedCoupon.value);
    }
    if (appliedCoupon.type === 2) {
      return Math.min(basePriceCents, Math.round((basePriceCents * appliedCoupon.value) / 100));
    }
    return 0;
  }, [appliedCoupon, basePriceCents]);

  const estimatedTotalCents = Math.max(0, basePriceCents - discountCents);

  return (
    <div className="space-y-6">
      <div>
        <h1 className="text-xl font-semibold text-foreground">{t('plan.title')}</h1>
        <p className="mt-1 text-sm text-secondary">{t('plan.subtitle')}</p>
      </div>

      {allTags.length > 0 && (
        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            onClick={() => setSelectedTag('ALL')}
            className={cn(
              'rounded-lg px-3 py-1.5 text-xs font-medium transition-colors duration-150 cursor-pointer',
              selectedTag === 'ALL'
                ? 'bg-brand text-brand-fg'
                : 'border border-border bg-surface text-secondary hover:text-foreground',
            )}
          >
            {t('common.all')}
          </button>
          {allTags.map((tag) => (
            <button
              key={tag}
              type="button"
              onClick={() => setSelectedTag(tag)}
              className={cn(
                'rounded-lg px-3 py-1.5 text-xs font-medium transition-colors duration-150 cursor-pointer',
                selectedTag === tag
                  ? 'bg-brand text-brand-fg'
                  : 'border border-border bg-surface text-secondary hover:text-foreground',
              )}
            >
              {tag}
            </button>
          ))}
        </div>
      )}

      {plansQuery.isLoading ? (
        <div className="rounded-xl border border-border bg-surface p-8 text-sm text-secondary">
          {t('common.loading')}
        </div>
      ) : filteredPlans.length === 0 ? (
        <div className="rounded-xl border border-border bg-surface p-8 text-center text-sm text-secondary">
          {t('common.empty')}
        </div>
      ) : (
        <div className="grid grid-cols-1 gap-5 md:grid-cols-2 lg:grid-cols-3">
          {filteredPlans.map((plan) => {
            const periods = getAvailablePeriods(plan);
            const headlinePeriod = periods[0];
            const isSoldOut =
              !plan.sell ||
              plan.capacity_limit === 'Sold out' ||
              plan.capacity_limit === 0 ||
              periods.length === 0;

            return (
              <div
                key={plan.id}
                className="flex flex-col justify-between rounded-xl border border-border bg-surface p-6"
              >
                <div>
                  <div className="flex items-start justify-between gap-2">
                    <h2 className="text-lg font-semibold text-foreground">{plan.name}</h2>
                    {plan.tags.length > 0 && (
                      <div className="flex flex-wrap gap-1">
                        {plan.tags.map((tag) => (
                          <span
                            key={tag}
                            className="rounded-md bg-brand-soft px-2 py-0.5 text-xs font-medium text-brand"
                          >
                            {tag}
                          </span>
                        ))}
                      </div>
                    )}
                  </div>

                  {headlinePeriod && (
                    <div className="mt-4 flex items-baseline gap-1.5 tabular-nums">
                      <span className="text-3xl font-semibold text-foreground">
                        {formatCents(headlinePeriod.priceCents, currencySymbol)}
                      </span>
                      <span className="text-sm text-secondary">
                        / {t(`plan.period.${headlinePeriod.key}`)}
                      </span>
                    </div>
                  )}

                  <div className="mt-4 grid grid-cols-2 gap-3 border-y border-border py-3 text-xs">
                    <div>
                      <span className="text-secondary">{t('plan.trafficQuota')}</span>
                      <p className="mt-0.5 font-semibold text-foreground tabular-nums">
                        {formatPlanQuota(plan.transfer_enable)}
                      </p>
                    </div>
                    <div>
                      <span className="text-secondary">{t('dash.speedLimit')}</span>
                      <p className="mt-0.5 font-semibold text-foreground tabular-nums">
                        {plan.speed_limit ? `${plan.speed_limit} Mbps` : t('dash.unlimitedSpeed')}
                      </p>
                    </div>
                  </div>

                  {plan.content && (
                    <div className="xb-markdown mt-4 text-sm">
                      <ReactMarkdown remarkPlugins={[remarkGfm]}>{plan.content}</ReactMarkdown>
                    </div>
                  )}
                </div>

                <div className="mt-6 pt-2">
                  <Button
                    type="button"
                    className="w-full"
                    disabled={isSoldOut}
                    onClick={() => openPlanCheckout(plan)}
                  >
                    {isSoldOut ? t('plan.soldOut') : t('plan.selectPlan')}
                  </Button>
                </div>
              </div>
            );
          })}
        </div>
      )}

      {/* Billing Cycle & Coupon Trial Modal */}
      <Dialog
        open={checkoutPlan !== null}
        onOpenChange={(open) => {
          if (!open) setCheckoutPlan(null);
        }}
      >
        <DialogContent className="max-w-lg">
          {checkoutPlan && (
            <>
              <DialogHeader>
                <DialogTitle>{t('plan.checkoutTitle')}</DialogTitle>
                <DialogDescription>{checkoutPlan.name}</DialogDescription>
              </DialogHeader>

              <div className="space-y-5">
                <div className="space-y-2">
                  <Label>{t('plan.choosePeriod')}</Label>
                  <div className="grid grid-cols-2 gap-2">
                    {modalPeriods.map((period) => {
                      const active = period.key === selectedPeriod;
                      return (
                        <button
                          key={period.key}
                          type="button"
                          onClick={() => {
                            setSelectedPeriod(period.key);
                            if (
                              appliedCoupon?.limit_period &&
                              appliedCoupon.limit_period.length > 0 &&
                              !appliedCoupon.limit_period.includes(period.key)
                            ) {
                              setAppliedCoupon(null);
                            }
                          }}
                          className={cn(
                            'flex items-center justify-between rounded-lg border px-3 py-2.5 text-left text-sm transition-colors duration-150 cursor-pointer tabular-nums',
                            active
                              ? 'border-brand bg-brand-soft text-brand font-medium'
                              : 'border-border bg-surface text-foreground hover:bg-subtle',
                          )}
                        >
                          <span>{t(`plan.period.${period.key}`)}</span>
                          <span className="font-semibold">
                            {formatCents(period.priceCents, currencySymbol)}
                          </span>
                        </button>
                      );
                    })}
                  </div>
                </div>

                <div className="space-y-2">
                  <Label htmlFor="coupon-input">{t('plan.couponLabel')}</Label>
                  <div className="flex items-center gap-2">
                    <Input
                      id="coupon-input"
                      value={couponInput}
                      onChange={(e) => {
                        setCouponInput(e.target.value);
                        if (appliedCoupon && e.target.value.trim() !== appliedCoupon.code) {
                          setAppliedCoupon(null);
                        }
                      }}
                      placeholder={t('plan.couponPlaceholder')}
                    />
                    <Button
                      type="button"
                      variant="outline"
                      disabled={!couponInput.trim() || couponMutation.isPending}
                      onClick={() => couponMutation.mutate()}
                    >
                      <Tag className="h-4 w-4" />
                      <span>{t('plan.verifyCoupon')}</span>
                    </Button>
                  </div>
                  {appliedCoupon && (
                    <p className="inline-flex items-center gap-1.5 text-xs font-medium text-success">
                      <Check className="h-3.5 w-3.5" />
                      <span>{t('plan.couponApplied', { name: appliedCoupon.name })}</span>
                    </p>
                  )}
                </div>

                <div className="space-y-2 border-t border-border pt-4 text-sm tabular-nums">
                  <div className="flex items-center justify-between text-secondary">
                    <span>{t('plan.subtotal')}</span>
                    <span>{formatCents(basePriceCents, currencySymbol)}</span>
                  </div>
                  {discountCents > 0 && (
                    <div className="flex items-center justify-between text-success">
                      <span>{t('plan.discount')}</span>
                      <span>-{formatCents(discountCents, currencySymbol)}</span>
                    </div>
                  )}
                  <div className="flex items-center justify-between pt-1 text-base font-semibold text-foreground">
                    <span>{t('plan.estimatedTotal')}</span>
                    <span>{formatCents(estimatedTotalCents, currencySymbol)}</span>
                  </div>
                </div>

                <Button
                  type="button"
                  className="w-full"
                  disabled={createOrderMutation.isPending}
                  onClick={() => createOrderMutation.mutate()}
                >
                  {t('plan.createOrderBtn')}
                </Button>
              </div>
            </>
          )}
        </DialogContent>
      </Dialog>
    </div>
  );
}
