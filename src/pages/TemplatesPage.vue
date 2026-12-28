<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { useRoute, useRouter } from "vue-router";
import PageHeader from "@/components/patterns/PageHeader.vue";
import ExportTemplates from "@/components/templates/ExportTemplates.vue";
import SummaryTemplates from "@/components/templates/SummaryTemplates.vue";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";

const route = useRoute();
const router = useRouter();
const tab = computed({
  get: () => (route.query.tab === "export" ? "export" : "summary"),
  set: (t) => void router.replace({ query: t === "export" ? { tab: t } : {} }),
});
// A tab stays once opened, so switching does not lose an unsaved draft.
const opened = ref(new Set<string>());
watch(tab, (t) => opened.value.add(t), { immediate: true });
</script>

<template>
  <div>
    <PageHeader title="範本" description="設定摘要的內容，以及匯出檔案的內容與樣式。" />
    <Tabs v-model="tab" class="gap-5 px-8 py-6">
      <TabsList aria-label="範本種類">
        <TabsTrigger value="summary">摘要範本</TabsTrigger>
        <TabsTrigger value="export">匯出範本</TabsTrigger>
      </TabsList>
      <TabsContent value="summary" force-mount :hidden="tab !== 'summary'"><SummaryTemplates v-if="opened.has('summary')" /></TabsContent>
      <TabsContent value="export" force-mount :hidden="tab !== 'export'"><ExportTemplates v-if="opened.has('export')" /></TabsContent>
    </Tabs>
  </div>
</template>
