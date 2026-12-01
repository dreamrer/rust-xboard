import { useQuery } from '@tanstack/react-query';
import { BookOpen, Search } from 'lucide-react';
import { useEffect, useMemo, useState } from 'react';
import ReactMarkdown from 'react-markdown';
import remarkGfm from 'remark-gfm';
import { ApiRequestError, apiClient, type Schemas, unwrapEnvelope } from '@/api/client';
import { Input } from '@/components/ui/input';
import { formatDate } from '@/lib/format';
import { cn } from '@/lib/utils';
import { useI18n } from '@/providers/i18n';

function isSingleArticle(
  val: Schemas['KnowledgeFetchResponse'],
): val is Schemas['KnowledgeDto'] {
  return (
    typeof val === 'object' &&
    val !== null &&
    'id' in val &&
    typeof val.id === 'number' &&
    'title' in val &&
    typeof val.title === 'string'
  );
}

export function KnowledgePage() {
  const { locale, t } = useI18n();
  const [selectedCategory, setSelectedCategory] = useState<string>('ALL');
  const [keyword, setKeyword] = useState('');
  const [activeId, setActiveId] = useState<number | null>(null);

  const categoriesQuery = useQuery({
    queryKey: ['user', 'knowledge-categories'],
    queryFn: async () => unwrapEnvelope(await apiClient.GET('/api/v1/user/knowledge/getCategory')),
  });

  const listQuery = useQuery({
    queryKey: ['user', 'knowledge-list', locale, keyword.trim()],
    queryFn: async () => {
      const data = unwrapEnvelope(
        await apiClient.GET('/api/v1/user/knowledge/fetch', {
          params: {
            query: {
              language: locale,
              keyword: keyword.trim() || undefined,
            },
          },
        }),
      );
      if (isSingleArticle(data)) {
        return { [data.category]: [data] };
      }
      return data;
    },
  });

  const flatArticles = useMemo(() => {
    const grouped = listQuery.data ?? {};
    const items: Schemas['KnowledgeDto'][] = [];
    for (const [category, arr] of Object.entries(grouped)) {
      if (selectedCategory !== 'ALL' && category !== selectedCategory) continue;
      for (const doc of arr) {
        items.push(doc);
      }
    }
    return items;
  }, [listQuery.data, selectedCategory]);

  useEffect(() => {
    if (flatArticles.length === 0) {
      setActiveId(null);
      return;
    }
    if (activeId === null || !flatArticles.some((doc) => doc.id === activeId)) {
      setActiveId(flatArticles[0]?.id ?? null);
    }
  }, [activeId, flatArticles]);

  const articleQuery = useQuery({
    queryKey: ['user', 'knowledge-article', activeId],
    queryFn: async () => {
      if (activeId === null) {
        throw new ApiRequestError('Article does not exist');
      }
      const data = unwrapEnvelope(
        await apiClient.GET('/api/v1/user/knowledge/fetch', {
          params: { query: { id: activeId } },
        }),
      );
      if (!isSingleArticle(data)) {
        throw new ApiRequestError('Article does not exist');
      }
      return data;
    },
    enabled: activeId !== null,
  });

  const categories = useMemo(() => {
    if (categoriesQuery.data && categoriesQuery.data.length > 0) {
      return categoriesQuery.data;
    }
    return Object.keys(listQuery.data ?? {});
  }, [categoriesQuery.data, listQuery.data]);

  return (
    <div className="space-y-6">
      <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
        <div>
          <h1 className="text-xl font-semibold text-foreground">{t('docs.title')}</h1>
          <p className="mt-1 text-sm text-secondary">{t('docs.subtitle')}</p>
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

      {/* Category Filter */}
      {categories.length > 0 && (
        <div className="flex flex-wrap items-center gap-1.5">
          <button
            type="button"
            onClick={() => setSelectedCategory('ALL')}
            className={cn(
              'rounded-lg px-3 py-1.5 text-xs font-medium transition-colors duration-150 cursor-pointer',
              selectedCategory === 'ALL'
                ? 'bg-brand text-brand-fg'
                : 'border border-border bg-surface text-secondary hover:text-foreground',
            )}
          >
            {t('common.all')}
          </button>
          {categories.map((cat) => (
            <button
              key={cat}
              type="button"
              onClick={() => setSelectedCategory(cat)}
              className={cn(
                'rounded-lg px-3 py-1.5 text-xs font-medium transition-colors duration-150 cursor-pointer',
                selectedCategory === cat
                  ? 'bg-brand text-brand-fg'
                  : 'border border-border bg-surface text-secondary hover:text-foreground',
              )}
            >
              {cat}
            </button>
          ))}
        </div>
      )}

      {listQuery.isLoading ? (
        <div className="rounded-xl border border-border bg-surface p-8 text-sm text-secondary">
          {t('common.loading')}
        </div>
      ) : flatArticles.length === 0 ? (
        <div className="rounded-xl border border-border bg-surface p-10 text-center text-sm text-secondary">
          {t('common.empty')}
        </div>
      ) : (
        <div className="grid grid-cols-1 gap-6 lg:grid-cols-12">
          {/* Article Sidebar */}
          <aside className="rounded-xl border border-border bg-surface p-3 lg:col-span-4 h-fit">
            <div className="divide-y divide-border">
              {flatArticles.map((doc) => {
                const selected = doc.id === activeId;
                return (
                  <button
                    key={doc.id}
                    type="button"
                    onClick={() => setActiveId(doc.id)}
                    className={cn(
                      'flex w-full flex-col gap-1 rounded-lg px-3 py-3 text-left transition-colors duration-150 cursor-pointer',
                      selected
                        ? 'bg-brand-soft text-brand'
                        : 'text-foreground hover:bg-subtle',
                    )}
                  >
                    <span className="text-sm font-medium leading-snug">{doc.title}</span>
                    <span className="text-xs opacity-75 tabular-nums">
                      {doc.category} · {formatDate(doc.updated_at)}
                    </span>
                  </button>
                );
              })}
            </div>
          </aside>

          {/* Markdown Article Reader */}
          <article className="rounded-xl border border-border bg-surface p-6 sm:p-8 lg:col-span-8 min-h-96">
            {articleQuery.isLoading ? (
              <p className="text-sm text-secondary">{t('common.loading')}</p>
            ) : articleQuery.data ? (
              <div>
                <div className="mb-6 border-b border-border pb-4">
                  <div className="flex items-center gap-2 text-xs text-brand font-medium">
                    <BookOpen className="h-3.5 w-3.5" />
                    <span>{articleQuery.data.category}</span>
                    <span className="text-muted">·</span>
                    <span className="text-secondary tabular-nums">
                      {formatDate(articleQuery.data.updated_at)}
                    </span>
                  </div>
                  <h2 className="mt-2 text-xl font-semibold text-foreground">
                    {articleQuery.data.title}
                  </h2>
                </div>

                <div className="xb-markdown">
                  <ReactMarkdown remarkPlugins={[remarkGfm]}>
                    {articleQuery.data.body ?? ''}
                  </ReactMarkdown>
                </div>
              </div>
            ) : (
              <p className="text-sm text-secondary">{t('common.empty')}</p>
            )}
          </article>
        </div>
      )}
    </div>
  );
}
