<script setup lang="ts">
import type { ApiEnvelope, PluginDto } from '~/types/api';

const route = useRoute();
const { request } = useApi();
const pluginId = route.params.id as string;
const slug = route.params.slug as string;
const { data: plugin } = await useAsyncData(`plugin:${pluginId}`, async () => {
  const response = await request<ApiEnvelope<PluginDto>>(`/plugins/${encodeURIComponent(pluginId)}`);
  return response.data;
});
const { data, error, refresh } = await useAsyncData(`plugin-dashboard:${pluginId}`, async () => {
  const response = await request<ApiEnvelope<Record<string, unknown>>>(`/plugins/${encodeURIComponent(pluginId)}/admin/data`);
  return response.data;
});
const title = computed(() => plugin.value?.admin_page?.slug === slug ? plugin.value.admin_page.title : pluginId);
const rows = computed(() => Object.entries(data.value ?? {}));

function display(value: unknown): string {
  return typeof value === 'string' ? value : JSON.stringify(value, null, 2) ?? String(value);
}
</script>

<template>
  <div class="grid gap-5">
    <NuxtLink :to="`/plugins/${encodeURIComponent(pluginId)}`" class="text-sm text-[var(--ir-text-muted)] hover:text-white">
      ← Back to plugin
    </NuxtLink>
    <div class="flex items-center justify-between">
      <h2 class="text-xl font-bold tracking-tight">{{ title }}</h2>
      <button class="rounded border border-[var(--ir-border)] px-3 py-1.5 text-sm" @click="refresh()">Refresh</button>
    </div>
    <p v-if="error" class="text-sm text-red-300">Dashboard data is unavailable.</p>
    <div v-else class="grid gap-3 md:grid-cols-2">
      <section v-for="[key, value] in rows" :key="key" class="glass-pane p-4">
        <h3 class="mb-2 text-xs font-semibold uppercase tracking-wide text-[var(--ir-text-muted)]">{{ key.replaceAll('_', ' ') }}</h3>
        <pre class="whitespace-pre-wrap break-words font-mono text-sm">{{ display(value) }}</pre>
      </section>
      <p v-if="!rows.length" class="text-sm text-[var(--ir-text-muted)]">No dashboard data.</p>
    </div>
  </div>
</template>
