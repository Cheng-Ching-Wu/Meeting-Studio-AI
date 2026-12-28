<script setup lang="ts">
// The exported document as it will look in Word. Colours are the file's own
// (src-tauri/src/export.rs), not the app theme's: the page is always white.
import { computed } from "vue";
import type { ExportBlock, ExportTemplateInput } from "@/types/backend";

const props = defineProps<{ blocks: ExportBlock[]; template: ExportTemplateInput; footer: boolean; truncated: boolean }>();
const formal = computed(() => props.template.look === "formal");
/** Points to CSS pixels. */
const fontSize = computed(() => `${(props.template.fontPt * 4) / 3}px`);
/** Heading sizes relative to body text; Word adds fixed steps to the body size. */
const em = (extraPt: number) => `${(props.template.fontPt + extraPt) / props.template.fontPt}em`;
</script>

<template>
  <article class="paper selectable" :class="{ formal }" :style="{ fontSize }">
    <template v-for="(b, i) in blocks" :key="i">
      <h2 v-if="b.kind === 'title'" class="title" :style="{ fontSize: em(7) }">{{ b.value }}</h2>
      <component :is="b.value.level === 1 ? 'h3' : 'h4'" v-else-if="b.kind === 'heading'" :style="{ fontSize: em(b.value.level === 1 ? 4 : 2) }">{{ b.value.text }}</component>
      <p v-else-if="b.kind === 'warning'" class="warning">{{ b.value }}</p>
      <template v-else-if="b.kind === 'fields'">
        <p v-for="[k, v] in b.value" :key="k"><b>{{ k }}：</b>{{ v }}</p>
      </template>
      <template v-else-if="b.kind === 'text'">
        <p>{{ b.value.text }}</p>
        <p v-if="b.value.remark">{{ b.value.remark }}</p>
      </template>
      <template v-else-if="b.kind === 'items'">
        <p v-for="([text, suffix], n) in b.value" :key="n">・{{ text }}{{ suffix }}</p>
      </template>
      <template v-else-if="b.kind === 'lines'">
        <p v-for="([head, text], n) in b.value" :key="n"><b v-if="head" class="head">{{ head }}　</b>{{ text }}</p>
      </template>
      <table v-else-if="b.kind === 'table'" :class="{ middle: b.value.middle }">
        <colgroup><col v-for="(w, n) in b.value.widths" :key="n" :style="{ width: `${w}%` }" /></colgroup>
        <thead v-if="!b.value.rowNames">
          <tr><th v-for="h in b.value.head" :key="h" scope="col">{{ h }}</th></tr>
        </thead>
        <tbody>
          <tr v-for="(row, n) in b.value.rows" :key="n">
            <component :is="b.value.rowNames && m === 0 ? 'th' : 'td'" v-for="(cell, m) in row" :key="m" :scope="b.value.rowNames && m === 0 ? 'row' : undefined">{{ cell }}</component>
          </tr>
        </tbody>
      </table>
    </template>
    <p v-if="truncated" class="note">…（預覽只顯示開頭，完整內容會寫入檔案）</p>
    <p v-if="footer" class="note footer">頁尾：第 1 頁，共 N 頁</p>
  </article>
</template>

<style scoped>
.paper {
  max-width: 42rem;
  margin: 0 auto;
  padding: 2.75rem clamp(1.25rem, 8%, 3.25rem) 1.75rem;
  background: #fff;
  color: #1c2230;
  font-family: Calibri, "Microsoft JhengHei", sans-serif;
  line-height: 1.5;
  overflow-wrap: anywhere;
  box-shadow: 0 1px 8px rgb(0 0 0 / 0.25);
}
.paper p {
  white-space: pre-line;
}
.title,
h3,
h4 {
  font-weight: 700;
  line-height: 1.4;
}
.head {
  color: #4b5563;
}
.warning {
  color: #b45309;
}
table {
  width: 100%;
  margin-bottom: 1.5em;
  border-collapse: collapse;
  table-layout: fixed;
}
th,
td {
  padding: 0.25em 0.5em;
  border: 1px solid #c9ced9;
  text-align: left;
  vertical-align: top;
  white-space: pre-line;
}
.middle td,
.middle th {
  vertical-align: middle;
}
th {
  background: #eef0f4;
}
.paper .note {
  margin-top: 2em;
  color: #586174;
  font-size: 12px;
  text-align: center;
}
.paper .footer {
  padding-top: 0.75em;
  border-top: 1px dashed #c9ced9;
}
.formal p {
  margin-bottom: 0.35em;
}
.formal .title {
  margin-bottom: 0.7em;
  padding-bottom: 0.25em;
  border-bottom: 3px double #1f3a5f;
  color: #1f3a5f;
  text-align: center;
}
.formal h3 {
  margin: 1em 0 0.4em;
  padding-bottom: 0.15em;
  border-bottom: 1px solid #1f3a5f;
  color: #1f3a5f;
}
.formal h4 {
  margin: 0.6em 0 0.2em;
  color: #2f5c8f;
}
.formal th,
.formal td {
  border-color: #a9b8cc;
}
.formal thead th {
  background: #1f3a5f;
  color: #fff;
}
.formal tbody th {
  background: #e6ecf4;
  color: #1f3a5f;
}
</style>
