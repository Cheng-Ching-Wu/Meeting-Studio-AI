<script setup lang="ts">
// Speakers of the current version (F-06): name, colour, talk time, merge.
import { computed, ref } from "vue";
import { Merge, Plus, Trash2 } from "@lucide/vue";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { formatClock } from "@/lib/format";
import { SPEAKER_COLORS, speakerColor, speakerName } from "@/lib/transcript";
import type { Speaker } from "@/types/backend";

const props = defineProps<{
  speakers: Speaker[];
  /** Speaking time per speaker id, in ms; a speaker without segments has no entry. */
  talkTime: Map<string, number>;
}>();

const emit = defineEmits<{
  rename: [speaker: Speaker, name: string | null];
  color: [speaker: Speaker, colorIndex: number];
  merge: [from: Speaker, into: Speaker];
  add: [];
  remove: [speaker: Speaker];
}>();

const total = computed(() => [...props.talkTime.values()].reduce((a, b) => a + b, 0));
function share(id: string): string {
  const t = props.talkTime.get(id) ?? 0;
  return total.value ? `${Math.round((t / total.value) * 100)}%` : "0%";
}

const openId = ref<string | null>(null);
const draft = ref("");

function opened(s: Speaker, open: boolean) {
  if (open) {
    openId.value = s.id;
    draft.value = s.displayName ?? "";
  } else if (openId.value === s.id) {
    saveName(s);
    openId.value = null;
  }
}

function saveName(s: Speaker) {
  const name = draft.value.trim() || null;
  if (name !== (s.displayName ?? null)) emit("rename", s, name);
}
</script>

<template>
  <ul class="flex flex-wrap items-center gap-1.5 text-xs" aria-label="講者">
    <li v-for="s in speakers" :key="s.id">
      <Popover :open="openId === s.id" @update:open="opened(s, $event)">
        <PopoverTrigger as-child>
          <button
            type="button"
            class="flex items-center gap-1.5 rounded-md px-2 py-1 hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring"
            :aria-label="`${speakerName(s)}，發言 ${formatClock(talkTime.get(s.id) ?? 0)}，按一下編輯`"
          >
            <span class="size-2 rounded-full" :style="{ backgroundColor: speakerColor(s.colorIndex) }" aria-hidden="true" />
            <span class="font-medium">{{ speakerName(s) }}</span>
            <span class="text-muted-foreground">{{ formatClock(talkTime.get(s.id) ?? 0) }} · {{ share(s.id) }}</span>
          </button>
        </PopoverTrigger>
        <PopoverContent align="start" class="flex w-72 flex-col gap-3">
          <div class="flex flex-col gap-1.5">
            <label :for="`speaker-name-${s.id}`" class="text-xs font-medium">名稱</label>
            <Input
              :id="`speaker-name-${s.id}`"
              v-model="draft"
              :placeholder="`講者 ${s.label}`"
              maxlength="50"
              @keydown.enter.prevent="opened(s, false)"
            />
          </div>
          <div class="flex flex-col gap-1.5">
            <span class="text-xs font-medium">顏色</span>
            <div class="flex gap-1.5" role="group" aria-label="講者顏色">
              <button
                v-for="i in SPEAKER_COLORS"
                :key="i"
                type="button"
                class="size-6 rounded-full border-2 focus-visible:outline-2 focus-visible:outline-ring"
                :class="s.colorIndex === i - 1 ? 'border-foreground' : 'border-transparent'"
                :style="{ backgroundColor: speakerColor(i - 1) }"
                :aria-label="`顏色 ${i}`"
                :aria-pressed="s.colorIndex === i - 1"
                @click="emit('color', s, i - 1)"
              />
            </div>
          </div>
          <div v-if="speakers.length > 1" class="flex flex-col gap-1">
            <span class="text-xs font-medium">併入其他講者</span>
            <p class="text-xs text-muted-foreground">講者分離把同一個人分成兩位時使用。</p>
            <div class="flex flex-wrap gap-1">
              <Button
                v-for="o in speakers.filter((x) => x.id !== s.id)"
                :key="o.id"
                variant="outline"
                size="sm"
                class="h-7 gap-1.5 text-xs"
                @click="
                  openId = null;
                  emit('merge', s, o);
                "
              >
                <Merge class="size-3" aria-hidden="true" />
                <span class="size-2 rounded-full" :style="{ backgroundColor: speakerColor(o.colorIndex) }" aria-hidden="true" />
                {{ speakerName(o) }}
              </Button>
            </div>
          </div>
          <div class="flex flex-col gap-1 border-t border-border pt-3">
            <Button
              variant="ghost"
              size="sm"
              class="h-7 justify-start gap-1.5 text-xs text-destructive hover:text-destructive"
              :disabled="talkTime.has(s.id)"
              @click="
                openId = null;
                emit('remove', s);
              "
            >
              <Trash2 class="size-3.5" aria-hidden="true" />移除講者
            </Button>
            <p v-if="talkTime.has(s.id)" class="text-xs text-muted-foreground">還有段落的講者不能移除；請先把段落改給其他講者，或併入其他講者。</p>
          </div>
        </PopoverContent>
      </Popover>
    </li>
    <li>
      <Button variant="ghost" size="sm" class="h-7 gap-1 text-xs text-muted-foreground" @click="emit('add')">
        <Plus class="size-3.5" aria-hidden="true" />新增講者
      </Button>
    </li>
  </ul>
</template>
