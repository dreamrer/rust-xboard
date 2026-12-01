import { useQuery } from '@tanstack/react-query';
import { RefreshCw, Search } from 'lucide-react';
import { useMemo, useState } from 'react';
import { apiClient, unwrapRaw } from '@/api/client';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { formatDateTime } from '@/lib/format';
import { cn } from '@/lib/utils';
import { useI18n } from '@/providers/i18n';

export function NodesPage() {
  const { t } = useI18n();
  const [protocolFilter, setProtocolFilter] = useState<string>('ALL');
  const [keyword, setKeyword] = useState('');

  const nodesQuery = useQuery({
    queryKey: ['user', 'nodes'],
    queryFn: async () => unwrapRaw(await apiClient.GET('/api/v1/user/server/fetch')),
    refetchInterval: 30_000,
  });

  const nodes = nodesQuery.data?.data ?? [];

  const protocols = useMemo(() => {
    const set = new Set<string>();
    for (const node of nodes) {
      if (node.type) set.add(node.type.toUpperCase());
    }
    return Array.from(set).sort();
  }, [nodes]);

  const filteredNodes = useMemo(() => {
    const kw = keyword.trim().toLowerCase();
    return nodes.filter((node) => {
      if (protocolFilter !== 'ALL' && node.type.toUpperCase() !== protocolFilter) {
        return false;
      }
      if (!kw) return true;
      return (
        node.name.toLowerCase().includes(kw) ||
        node.tags.some((tag) => tag.toLowerCase().includes(kw))
      );
    });
  }, [keyword, nodes, protocolFilter]);

  const onlineCount = useMemo(
    () => nodes.filter((n) => n.is_online === 1).length,
    [nodes],
  );

  return (
    <div className="space-y-6">
      <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
        <div>
          <h1 className="text-xl font-semibold text-foreground">{t('node.title')}</h1>
          <p className="mt-1 text-sm text-secondary">{t('node.subtitle')}</p>
        </div>

        <div className="flex items-center gap-3">
          <span className="text-xs font-medium text-secondary tabular-nums">
            {t('node.online')}: {onlineCount} / {nodes.length}
          </span>
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={nodesQuery.isFetching}
            onClick={() => void nodesQuery.refetch()}
          >
            <RefreshCw className={cn('h-3.5 w-3.5', nodesQuery.isFetching && 'animate-spin')} />
            <span>{t('common.refresh')}</span>
          </Button>
        </div>
      </div>

      {/* Filters */}
      <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
        <div className="flex flex-wrap items-center gap-1.5">
          <button
            type="button"
            onClick={() => setProtocolFilter('ALL')}
            className={cn(
              'rounded-lg px-3 py-1.5 text-xs font-medium transition-colors duration-150 cursor-pointer',
              protocolFilter === 'ALL'
                ? 'bg-brand text-brand-fg'
                : 'border border-border bg-surface text-secondary hover:text-foreground',
            )}
          >
            {t('common.all')}
          </button>
          {protocols.map((proto) => (
            <button
              key={proto}
              type="button"
              onClick={() => setProtocolFilter(proto)}
              className={cn(
                'rounded-lg px-3 py-1.5 text-xs font-medium transition-colors duration-150 cursor-pointer',
                protocolFilter === proto
                  ? 'bg-brand text-brand-fg'
                  : 'border border-border bg-surface text-secondary hover:text-foreground',
              )}
            >
              {proto}
            </button>
          ))}
        </div>

        <div className="relative w-full sm:w-64">
          <Search className="pointer-events-none absolute top-1/2 left-3 h-4 w-4 -translate-y-1/2 text-muted" />
          <Input
            value={keyword}
            onChange={(e) => setKeyword(e.target.value)}
            placeholder={t('common.search')}
            className="pl-9"
          />
        </div>
      </div>

      {nodesQuery.isLoading ? (
        <div className="rounded-xl border border-border bg-surface p-8 text-sm text-secondary">
          {t('common.loading')}
        </div>
      ) : filteredNodes.length === 0 ? (
        <div className="rounded-xl border border-border bg-surface p-10 text-center text-sm text-secondary">
          {t('common.empty')}
        </div>
      ) : (
        <div className="overflow-hidden rounded-xl border border-border bg-surface">
          <div className="overflow-x-auto">
            <table className="w-full text-left text-sm">
              <thead>
                <tr className="border-b border-border bg-subtle/40 text-xs font-medium text-secondary">
                  <th className="px-4 py-3">{t('order.status')}</th>
                  <th className="px-4 py-3">{t('nav.nodes')}</th>
                  <th className="px-4 py-3">{t('node.protocol')}</th>
                  <th className="px-4 py-3">{t('dash.rate')}</th>
                  <th className="px-4 py-3">{t('node.tags')}</th>
                  <th className="px-4 py-3 text-right">{t('node.lastCheck')}</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-border tabular-nums">
                {filteredNodes.map((node) => {
                  const online = node.is_online === 1;
                  return (
                    <tr
                      key={`${node.type}-${node.id}`}
                      className="hover:bg-subtle/30 transition-colors duration-150"
                    >
                      <td className="px-4 py-3.5 whitespace-nowrap">
                        <span className="inline-flex items-center gap-2 text-xs font-medium">
                          <span
                            className={cn(
                              'h-2 w-2 rounded-full',
                              online ? 'bg-success' : 'bg-warning',
                            )}
                          />
                          <span className={online ? 'text-success' : 'text-warning'}>
                            {online ? t('node.online') : t('node.offline')}
                          </span>
                        </span>
                      </td>
                      <td className="px-4 py-3.5 font-medium text-foreground">{node.name}</td>
                      <td className="px-4 py-3.5">
                        <span className="inline-flex rounded-md bg-brand-soft px-2 py-0.5 text-xs font-semibold text-brand">
                          {node.type.toUpperCase()}
                        </span>
                      </td>
                      <td className="px-4 py-3.5">
                        <span className="inline-flex rounded-md border border-border bg-subtle px-2 py-0.5 text-xs font-medium text-foreground">
                          {String(node.rate)}x
                        </span>
                      </td>
                      <td className="px-4 py-3.5">
                        <div className="flex flex-wrap gap-1">
                          {node.tags.length > 0 ? (
                            node.tags.map((tag) => (
                              <span
                                key={tag}
                                className="rounded bg-subtle px-1.5 py-0.5 text-xs text-secondary"
                              >
                                {tag}
                              </span>
                            ))
                          ) : (
                            <span className="text-xs text-muted">—</span>
                          )}
                        </div>
                      </td>
                      <td className="px-4 py-3.5 text-right text-xs text-secondary whitespace-nowrap">
                        {formatDateTime(node.last_check_at)}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        </div>
      )}
    </div>
  );
}
