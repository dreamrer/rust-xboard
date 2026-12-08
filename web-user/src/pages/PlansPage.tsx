import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useNavigate } from '@tanstack/react-router';
import { Check, Tag } from 'lucide-react';
import { useMemo, useState } from 'react';
import ReactMarkdown from 'react-markdown';
import remarkGfm from 'remark-gfm';
import { ApiRequestError, apiClient, type Schemas, unwrapEnvelope } from '@/api/client';
import { Button } from '@/components/ui/button';
import { Card, SegmentedControl } from '@/components/ui/controls';
import { Modal } from '@/components/ui/dialog';
import { Input, Select } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import {
  formatBytes,
  formatCents,
  PLAN_PERIOD_KEYS,
  type PlanPeriodKey,
} from '@/lib/format';
import { useI18n } from '@/providers/i18n';
import { useToast } from '@/providers/toast';
import { Glass, RadioGroup } from "glisse";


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

  const tagOptions = useMemo(() => {
    const set = new Set<string>();
    for (const plan of plans) {
      for (const tag of plan.tags) {
        if (tag.trim()) set.add(tag.trim());
      }
    }
    const tags = Array.from(set);
    if (tags.length === 0) return [];
    return [
      { value: 'ALL', label: t('common.all') },
      ...tags.map((tag) => ({ value: tag, label: tag })),
    ];
  }, [plans, t]);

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
    <div className="space-y-7">
      <div className="space-y-4">
        <div>
          <h1 className="text-2xl font-bold tracking-tight text-foreground">{t('plan.title')}</h1>
          <p className="mt-1 text-sm text-secondary">{t('plan.subtitle')}</p>
        </div>

        {tagOptions.length > 0 &&
          (tagOptions.length <= 5 ? (
            <div className="xb-segmented-scroll">
              <SegmentedControl
                aria-label={t('plan.title')}
                items={tagOptions}
                value={selectedTag}
                onValueChange={setSelectedTag}
              />
            </div>
          ) : (
            <Select
              aria-label={t('plan.title')}
              className="w-full sm:w-72"
              items={tagOptions}
              value={selectedTag}
              onValueChange={(next) => setSelectedTag(next ?? 'ALL')}
            />
          ))}
      </div>

      {plansQuery.isLoading ? (
        <Card className="rounded-2xl p-8 text-sm text-secondary">
          {t('common.loading')}
        </Card>
      ) : filteredPlans.length === 0 ? (
        <Card className="rounded-2xl p-10 text-center text-sm text-secondary">
          {t('common.empty')}
        </Card>
      ) : (
        <div className="grid grid-cols-1 gap-6 md:grid-cols-2 lg:grid-cols-3">
          {filteredPlans.map((plan) => {
            const periods = getAvailablePeriods(plan);
            const headlinePeriod = periods[0];
            const isSoldOut =
              !plan.sell ||
              plan.capacity_limit === 'Sold out' ||
              plan.capacity_limit === 0 ||
              periods.length === 0;

            return (
              <Card
                key={plan.id}
                className="flex flex-col justify-between rounded-2xl p-6 sm:p-7"
              >
                <div>
                  <div>
                    <h2 className="text-xl font-bold text-foreground">{plan.name}</h2>
                    {plan.tags.length > 0 && (
                      <p className="mt-1 text-xs font-medium text-brand">
                        {plan.tags.join(' · ')}
                      </p>
                    )}
                  </div>

                  {headlinePeriod && (
                    <div className="mt-5 flex items-baseline gap-1.5 tabular-nums">
                      <span className="font-[var(--font-display)] text-3xl sm:text-4xl font-bold tracking-tight text-foreground">
                        {formatCents(headlinePeriod.priceCents, currencySymbol)}
                      </span>
                      <span className="text-sm text-secondary">
                        / {t(`plan.period.${headlinePeriod.key}`)}
                      </span>
                    </div>
                  )}

                  <div className="mt-5 grid grid-cols-2 gap-4 border-y border-border/80 py-3.5 text-xs">
                    <div>
                      <span className="text-secondary">{t('plan.trafficQuota')}</span>
                      <p className="mt-0.5 text-sm font-semibold text-foreground tabular-nums">
                        <span dir="ltr" className="inline-block">
                          {formatPlanQuota(plan.transfer_enable)}
                        </span>
                      </p>
                    </div>
                    <div>
                      <span className="text-secondary">{t('dash.speedLimit')}</span>
                      <p className="mt-0.5 text-sm font-semibold text-foreground tabular-nums">
                        {plan.speed_limit ? (
                          <span dir="ltr" className="inline-block">
                            {`${plan.speed_limit} Mbps`}
                          </span>
                        ) : (
                          t('dash.unlimitedSpeed')
                        )}
                      </p>
                    </div>
                  </div>

                  {plan.content && (
                    <div className="xb-markdown mt-5 text-sm">
                      <ReactMarkdown remarkPlugins={[remarkGfm]}>{plan.content}</ReactMarkdown>
                    </div>
                  )}
                </div>

                <div className="mt-7 pt-1">
                  <Button
                    type="button"
                    className="w-full"
                    variant={isSoldOut ? 'secondary' : 'default'}
                    disabled={isSoldOut}
                    onClick={() => openPlanCheckout(plan)}
                  >
                    {isSoldOut ? t('plan.soldOut') : t('plan.selectPlan')}
                  </Button>
                </div>
              </Card>
            );
          })}
        </div>
      )}

      {/* Billing Cycle & Coupon Trial Modal */}
      <Modal
        open={checkoutPlan !== null}
        onOpenChange={(open) => {
          if (!open) setCheckoutPlan(null);
        }}
        width="lg"
        title={t('plan.checkoutTitle')}
        footer={
          <Button
            type="button"
            className="w-full"
            loading={createOrderMutation.isPending}
            onClick={() => createOrderMutation.mutate()}
          >
            {t('plan.createOrderBtn')}
          </Button>
        }
      >
        {checkoutPlan && (
          <div className="space-y-5">
            <p className="text-sm text-secondary">{checkoutPlan.name}</p>

            <div className="space-y-2.5">
              <Label>{t('plan.choosePeriod')}</Label>
              <RadioGroup
                aria-label={t('plan.choosePeriod')}
                name="billing_period"
                className="grid grid-cols-2 gap-2.5"
                items={modalPeriods.map((period) => ({
                  value: period.key,
                  label: (
                    <span className="flex flex-1 items-center justify-between gap-3">
                      <span>{t(`plan.period.${period.key}`)}</span>
                      <span className="font-semibold">
                        {formatCents(period.priceCents, currencySymbol)}
                      </span>
                    </span>
                  ),
                }))}
                value={selectedPeriod}
                onValueChange={(next) => {
                  const period = modalPeriods.find((item) => item.key === next);
                  if (!period) return;
                  setSelectedPeriod(period.key);
                  if (
                    appliedCoupon?.limit_period &&
                    appliedCoupon.limit_period.length > 0 &&
                    !appliedCoupon.limit_period.includes(period.key)
                  ) {
                    setAppliedCoupon(null);
                  }
                }}
              />
            </div>

            <div className="space-y-2">
              <Label htmlFor="coupon-input">{t('plan.couponLabel')}</Label>
              <div className="flex items-center gap-2">
                <Input
                  id="coupon-input"
                  size="lg"
                  className="flex-1"
                  value={couponInput}
                  onValueChange={(value) => {
                    setCouponInput(value);
                    if (appliedCoupon && value.trim() !== appliedCoupon.code) {
                      setAppliedCoupon(null);
                    }
                  }}
                  placeholder={t('plan.couponPlaceholder')}
                />
                <Button
                  type="button"
                  variant="outline"
                  icon={<Tag />}
                  loading={couponMutation.isPending}
                  disabled={!couponInput.trim()}
                  onClick={() => couponMutation.mutate()}
                >
                  {t('plan.verifyCoupon')}
                </Button>
              </div>
              {appliedCoupon && (
                <p className="inline-flex items-center gap-1.5 text-xs font-medium text-success">
                  <Check className="h-3.5 w-3.5" />
                  <span>{t('plan.couponApplied', { name: appliedCoupon.name })}</span>
                </p>
              )}
            </div>

            <Glass variant="regular" className="space-y-2 rounded-xl p-4 text-sm tabular-nums">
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
              <div className="flex items-center justify-between border-t border-border/80 pt-2.5 text-base font-bold text-foreground">
                <span>{t('plan.estimatedTotal')}</span>
                <span>{formatCents(estimatedTotalCents, currencySymbol)}</span>
              </div>
            </Glass>
          </div>
        )}
      </Modal>
    </div>
  );
}
