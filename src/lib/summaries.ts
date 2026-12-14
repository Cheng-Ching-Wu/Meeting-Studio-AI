import type { SummaryItem, SummarySection } from "@/types/backend";

type SpeakerNames = Record<string, string>;

export function displaySpeakerNames(ids: Iterable<string>, names: SpeakerNames): string {
  return Array.from(ids).flatMap((id) => {
    const name = names[id];
    return name ? [name] : [];
  }).join("、");
}

export function sourceSpeakerLabel(item: SummaryItem, names: SpeakerNames): string {
  const speakers = displaySpeakerNames(item.speakerIds ?? [], names);
  return speakers ? `來源講者：${speakers}` : "";
}

export function sectionSpeakerIds(section: SummarySection): string[] | null {
  if (section.editedSpeakerIds !== undefined) return [...section.editedSpeakerIds];
  if (section.editedText !== undefined && !section.syncSpeakers) return null;
  return [...new Set(section.items.flatMap((item) => item.speakerIds ?? []))];
}

export function sectionSpeakerLabel(section: SummarySection, names: SpeakerNames): string {
  const ids = sectionSpeakerIds(section);
  return ids === null ? section.editedSpeakerLabel ?? "" : displaySpeakerNames(ids, names);
}

export function sectionText(section: SummarySection, names: SpeakerNames): string {
  if (section.editedText !== undefined) {
    const label = sectionSpeakerLabel(section, names);
    return label ? `${section.editedText}\n來源講者：${label}` : section.editedText;
  }
  return section.items.map((item) => {
    const label = sourceSpeakerLabel(item, names);
    return label ? `${item.text}（${label}）` : item.text;
  }).join("\n");
}

export function editedSpeakerNamesChanged(section: SummarySection, names: SpeakerNames): boolean {
  return Object.entries(section.editedSpeakerNames ?? {}).some(([id, previous]) => names[id] !== previous);
}
