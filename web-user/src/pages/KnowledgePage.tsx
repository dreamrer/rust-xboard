import { useQuery } from '@tanstack/react-query';
import { useEffect, useMemo, useState } from 'react';
import ReactMarkdown from 'react-markdown';
import remarkGfm from 'remark-gfm';
import { ApiRequestError, apiClient, type Schemas, unwrapEnvelope } from '@/api/client';
import { Card, SegmentedControl } from '@/components/ui/controls';
import { SearchField, Select } from '@/components/ui/input';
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

  const categoryOptions = useMemo(() => {
    const localeCats = Object.keys(listQuery.data ?? {});
    const cats =
      localeCats.length > 0
        ? localeCats
        : categoriesQuery.data && categoriesQuery.data.length > 0
          ? categoriesQuery.data
          : [];
    if (cats.length === 0) return [];
    return [
      { value: 'ALL', label: t('common.all') },
      ...cats.map((cat) => ({ value: cat, label: cat })),
    ];
  }, [categoriesQuery.data, listQuery.data, t]);

  useEffect(() => {
    if (
      selectedCategory !== 'ALL' &&
      categoryOptions.length > 0 &&
      !categoryOptions.some((opt) => opt.value === selectedCategory)
    ) {
      setSelectedCategory('ALL');
    }
  }, [categoryOptions, selectedCategory]);

  return (
    <div className="space-y-6">
      <div className="flex flex-col gap-3 sm:flex-row sm:items-end sm:justify-between">
        <div>
          <h1 className="text-2xl font-bold tracking-tight text-foreground">{t('docs.title')}</h1>
          <p className="mt-1 text-sm text-secondary">{t('docs.subtitle')}</p>
        </div>

        <search className="w-full sm:w-68">
          <SearchField
            name="keyword"
            enterKeyHint="search"
            value={keyword}
            onValueChange={setKeyword}
            placeholder={t('common.search')}
            aria-label={t('common.search')}
          />
        </search>
      </div>

      {categoryOptions.length > 0 &&
        (categoryOptions.length <= 5 ? (
          <div className="xb-segmented-scroll">
            <SegmentedControl
              aria-label={t('docs.title')}
              items={categoryOptions}
              value={selectedCategory}
              onValueChange={setSelectedCategory}
            />
          </div>
        ) : (
          <Select
            aria-label={t('docs.title')}
            className="w-full sm:w-72"
            items={categoryOptions}
            value={selectedCategory}
            onValueChange={(next) => setSelectedCategory(next ?? 'ALL')}
          />
        ))}

      {listQuery.isLoading ? (
        <Card className="rounded-2xl p-8 text-sm text-secondary">{t('common.loading')}</Card>
      ) : flatArticles.length === 0 ? (
        <Card className="rounded-2xl p-10 text-center text-sm text-secondary">
          {t('common.empty')}
        </Card>
      ) : (
        <div className="grid grid-cols-1 gap-6 lg:grid-cols-12">
          {/* Article Sidebar */}
          <aside className="lg:col-span-4 h-fit">
            <Card className="rounded-2xl p-2.5 space-y-1">
              {flatArticles.map((doc) => {
                const selected = doc.id === activeId;
                return (
                  <button
                    key={doc.id}
                    type="button"
                    onClick={() => setActiveId(doc.id)}
                    className={cn(
                      'flex w-full flex-col gap-1 rounded-xl px-3.5 py-3 text-start transition-[background-color,color] duration-150 cursor-pointer',
                      selected
                        ? 'bg-brand-soft text-brand'
                        : 'text-foreground hover:bg-subtle/75',
                    )}
                  >
                    <span className="text-sm font-semibold leading-snug">{doc.title}</span>
                    <span className="text-xs opacity-75 tabular-nums">
                      {doc.category} · {formatDate(doc.updated_at)}
                    </span>
                  </button>
                );
              })}
            </Card>
          </aside>

          {/* Markdown Article Reader */}
          <article className="lg:col-span-8">
            <Card className="rounded-2xl p-6 sm:p-8 min-h-96">
              {articleQuery.isLoading ? (
                <p className="text-sm text-secondary">{t('common.loading')}</p>
              ) : articleQuery.data ? (
                <div>
                  <div className="mb-6 border-b border-border/80 pb-5">
                    <h2 className="text-xl sm:text-2xl font-bold text-foreground">
                      {articleQuery.data.title}
                    </h2>
                    <p className="mt-1.5 text-xs text-secondary tabular-nums">
                      {articleQuery.data.category} · {formatDate(articleQuery.data.updated_at)}
                    </p>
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
            </Card>
          </article>
        </div>
      )}
    </div>
  );
}
