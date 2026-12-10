import { useEffect, useState } from "react";
import { useDismissOnBack } from "../mobile/backNavigation";
import { useTranslation } from "react-i18next";

import type { CueAnchor, CueOccurrence, CuePack, CuePlacementRule, MarkerKind } from "../desktopApi";
import { useApplyCuesStore } from "./applyCuesStore";
import { useCueLibraryStore } from "./cueLibraryStore";

const SECTION_KINDS: MarkerKind[] = [
  "intro", "verse", "pre_chorus", "chorus", "post_chorus", "bridge", "breakdown", "drop",
  "solo", "outro", "instrumental", "interlude", "refrain", "tag", "vamp", "ending", "turnaround",
];

type AnchorChoice = "section" | "sectionText" | "songStart" | "songEnd";
type OffsetUnit = "beats" | "bars";

/** Pulsos de la regla → (valor, unidad) para mostrar: compases si caen justos. */
function offsetToDisplay(rule: CuePlacementRule, beatsPerBar: number): { value: number; unit: OffsetUnit } {
  const quarters = rule.offset.unit === "quarters" ? rule.offset.count : 0;
  if (quarters !== 0 && quarters % beatsPerBar === 0) return { value: quarters / beatsPerBar, unit: "bars" };
  return { value: quarters, unit: "beats" };
}

/** La conversión que se guarda: siempre en pulsos (negras). */
export function offsetToQuarters(value: number, unit: OffsetUnit, beatsPerBar: number): number {
  return unit === "bars" ? value * beatsPerBar : value;
}

type Row = { rule: CuePlacementRule; value: number; unit: OffsetUnit };

let ruleCounter = 0;
const newRuleId = () => `rule_${Date.now()}_${(ruleCounter += 1)}`;

function anchorChoice(anchor: CueAnchor): AnchorChoice {
  return anchor.type;
}

/** Editor de las reglas de un pack (tabla: ancla, aparición, elementos, desplazamiento). */
export function CuePackEditor() {
  const { t } = useTranslation();
  const editing = useApplyCuesStore((state) => state.editing);
  const close = useApplyCuesStore((state) => state.closeEditor);
  const handlers = useCueLibraryStore((state) => state.handlers);
  const [name, setName] = useState("");
  const [rows, setRows] = useState<Row[]>([]);

  useEffect(() => {
    if (!editing) return;
    setName(editing.pack.name);
    setRows(
      editing.pack.rules.map((rule) => ({ rule, ...offsetToDisplay(rule, editing.beatsPerBar) })),
    );
  }, [editing]);
  useDismissOnBack(close, Boolean(editing));
  if (!editing) return null;
  const { pack, beatsPerBar } = editing;

  const patch = (index: number, change: Partial<Row>) =>
    setRows((current) => current.map((row, i) => (i === index ? { ...row, ...change } : row)));
  const patchRule = (index: number, change: Partial<CuePlacementRule>) =>
    setRows((current) =>
      current.map((row, i) => (i === index ? { ...row, rule: { ...row.rule, ...change } } : row)),
    );

  function setAnchorChoice(index: number, choice: AnchorChoice) {
    const anchor: CueAnchor =
      choice === "section"
        ? { type: "section", section: { kind: "verse", variant: null }, occurrence: { type: "all" } }
        : choice === "sectionText"
          ? { type: "sectionText", text: "" }
          : { type: choice };
    patchRule(index, { anchor });
  }

  function move(index: number, delta: number) {
    setRows((current) => {
      const target = index + delta;
      if (target < 0 || target >= current.length) return current;
      const next = [...current];
      [next[index], next[target]] = [next[target], next[index]];
      return next;
    });
  }

  function add() {
    setRows((current) => [
      ...current,
      {
        rule: {
          id: newRuleId(),
          itemIds: pack.items[0] ? [pack.items[0].id] : [],
          anchor: { type: "songStart" },
          offset: { unit: "quarters", count: 0 },
        },
        value: 0,
        unit: "beats",
      },
    ]);
  }

  function toggleItem(index: number, itemId: string) {
    const ids = rows[index].rule.itemIds;
    patchRule(index, {
      itemIds: ids.includes(itemId) ? ids.filter((id) => id !== itemId) : [...ids, itemId],
    });
  }

  async function save() {
    const rules: CuePlacementRule[] = rows.map((row) => ({
      ...row.rule,
      offset: { unit: "quarters", count: offsetToQuarters(row.value, row.unit, beatsPerBar) },
    }));
    await handlers?.savePack({ ...pack, name: name.trim() || pack.name, rules });
    close();
  }

  const occurrenceValue = (occurrence: CueOccurrence) => occurrence.type;

  return (
    <div className="lt-cue-assign-backdrop" role="presentation">
      <div className="lt-cue-assign lt-cue-editor" role="dialog" aria-modal="true" aria-label={t("cues.editor.title")}>
        <h2>{t("cues.editor.title")}</h2>
        <p className="lt-cue-editor-intro">{t("cues.editor.intro")}</p>
        <label className="lt-cue-field">
          <span>{t("cues.editor.name")}</span>
          <input value={name} onChange={(event) => setName(event.target.value)} />
        </label>
        <ol className="lt-cue-rules">
          {rows.map((row, index) => {
            const { anchor } = row.rule;
            return (
              <li key={row.rule.id} className="lt-cue-rule">
                <div className="lt-cue-rule-head">
                  <strong>{t("cues.editor.rule", { n: index + 1 })}</strong>
                  <span className="lt-cue-rule-tools">
                    <button type="button" aria-label={t("cues.editor.up")} onClick={() => move(index, -1)}>↑</button>
                    <button type="button" aria-label={t("cues.editor.down")} onClick={() => move(index, 1)}>↓</button>
                    <button
                      type="button"
                      aria-label={t("cues.editor.remove")}
                      onClick={() => setRows((current) => current.filter((_, i) => i !== index))}
                    >
                      ×
                    </button>
                  </span>
                </div>

                <div className="lt-cue-field">
                  <span>{t("cues.editor.cuesLabel")}</span>
                  <span className="lt-cue-rule-items">
                    {pack.items.map((item) => (
                      <label key={item.id} className="lt-cue-chip">
                        <input
                          type="checkbox"
                          checked={row.rule.itemIds.includes(item.id)}
                          onChange={() => toggleItem(index, item.id)}
                        />
                        {item.name}
                      </label>
                    ))}
                  </span>
                </div>

                <div className="lt-cue-field">
                  <span>{t("cues.editor.where")}</span>
                  <span className="lt-cue-inline">
                    <select
                      aria-label={t("cues.editor.anchor")}
                      value={anchorChoice(anchor)}
                      onChange={(event) => setAnchorChoice(index, event.target.value as AnchorChoice)}
                    >
                      <option value="section">{t("cues.editor.anchorSection")}</option>
                      <option value="sectionText">{t("cues.editor.anchorText")}</option>
                      <option value="songStart">{t("cues.editor.anchorStart")}</option>
                      <option value="songEnd">{t("cues.editor.anchorEnd")}</option>
                    </select>
                    {anchor.type === "section" ? (
                      <>
                        <select
                          aria-label={t("cues.editor.sectionKind")}
                          value={anchor.section.kind}
                          onChange={(event) =>
                            patchRule(index, {
                              anchor: { ...anchor, section: { ...anchor.section, kind: event.target.value as MarkerKind } },
                            })
                          }
                        >
                          {SECTION_KINDS.map((kind) => (
                            <option key={kind} value={kind}>
                              {t(`cues.editor.kinds.${kind}`, { defaultValue: kind })}
                            </option>
                          ))}
                        </select>
                        <input
                          type="number"
                          min={1}
                          className="lt-cue-narrow"
                          placeholder={t("cues.editor.variantAny")}
                          aria-label={t("cues.editor.variant")}
                          title={t("cues.editor.variantHelp")}
                          value={anchor.section.variant ?? ""}
                          onChange={(event) =>
                            patchRule(index, {
                              anchor: {
                                ...anchor,
                                section: { ...anchor.section, variant: event.target.value ? Number(event.target.value) : null },
                              },
                            })
                          }
                        />
                        <select
                          aria-label={t("cues.editor.occurrence")}
                          value={occurrenceValue(anchor.occurrence)}
                          onChange={(event) => {
                            const type = event.target.value;
                            const occurrence: CueOccurrence =
                              type === "nth" ? { type: "nth", n: 1 } : type === "last" ? { type: "last" } : { type: "all" };
                            patchRule(index, { anchor: { ...anchor, occurrence } });
                          }}
                        >
                          <option value="all">{t("cues.editor.occAll")}</option>
                          <option value="nth">{t("cues.editor.occNth")}</option>
                          <option value="last">{t("cues.editor.occLast")}</option>
                        </select>
                        {anchor.occurrence.type === "nth" ? (
                          <input
                            type="number"
                            min={1}
                            className="lt-cue-narrow"
                            aria-label={t("cues.editor.occurrenceN")}
                            value={anchor.occurrence.n}
                            onChange={(event) =>
                              patchRule(index, {
                                anchor: { ...anchor, occurrence: { type: "nth", n: Math.max(1, Number(event.target.value) || 1) } },
                              })
                            }
                          />
                        ) : null}
                      </>
                    ) : null}
                    {anchor.type === "sectionText" ? (
                      <input
                        aria-label={t("cues.editor.text")}
                        placeholder={t("cues.editor.textPlaceholder")}
                        value={anchor.text}
                        onChange={(event) => patchRule(index, { anchor: { type: "sectionText", text: event.target.value } })}
                      />
                    ) : null}
                  </span>
                </div>

                <div className="lt-cue-field">
                  <span>{t("cues.editor.offset")}</span>
                  <span className="lt-cue-inline">
                    <input
                      type="number"
                      className="lt-cue-narrow"
                      aria-label={t("cues.editor.offset")}
                      value={row.value}
                      onChange={(event) => patch(index, { value: Number(event.target.value) || 0 })}
                    />
                    <select
                      aria-label={t("cues.editor.offsetUnit")}
                      value={row.unit}
                      onChange={(event) => patch(index, { unit: event.target.value as OffsetUnit })}
                    >
                      <option value="beats">{t("cues.editor.beats")}</option>
                      <option value="bars">{t("cues.editor.bars")}</option>
                    </select>
                    <small>{t("cues.editor.offsetHint")}</small>
                  </span>
                </div>
              </li>
            );
          })}
        </ol>
        <div className="lt-cue-assign-actions">
          <button type="button" onClick={add}>{t("cues.editor.add")}</button>
          <button type="button" onClick={close}>{t("cues.assign.cancel")}</button>
          <button type="button" className="is-primary" onClick={() => void save()}>{t("cues.editor.save")}</button>
        </div>
      </div>
    </div>
  );
}

export type { CuePack };
