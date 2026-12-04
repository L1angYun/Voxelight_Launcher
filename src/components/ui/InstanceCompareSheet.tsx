import { useEffect, useState } from "react";
import { Check } from "lucide-react";
import { Dialog } from "./Dialog";
import "./fluted-surface.css";
import "./instance-compare-sheet.css";

export type CompareFieldKey = "version" | "loader" | "playtime" | "lastPlayed" | "memory";

export interface CompareInstanceColumn {
  id: string;
  name: string;
  values: Record<CompareFieldKey, string>;
}

export interface CompareFieldSpec {
  key: CompareFieldKey;
  label: string;
}

export interface ComputedCompareCell {
  id: string;
  value: string;
  diff: boolean;
  isBaseline: boolean;
}

export interface ComputedCompareRow {
  key: CompareFieldKey;
  label: string;
  cells: ComputedCompareCell[];
}

const MAX_COMPARE_COLUMNS = 3;
const MIN_COMPARE_COLUMNS = 2;

/** Builds comparison rows and flags values that differ from the pinned baseline column. */
export function computeCompareRows(
  columns: readonly CompareInstanceColumn[],
  baselineId: string | undefined,
  fields: readonly CompareFieldSpec[],
): ComputedCompareRow[] {
  const baseline = columns.find((col) => col.id === baselineId) ?? columns[0];
  return fields.map((field) => {
    const baseValue = baseline ? baseline.values[field.key].trim() : "";
    return {
      key: field.key,
      label: field.label,
      cells: columns.map((col) => {
        const value = col.values[field.key];
        const isBaseline = baseline?.id === col.id;
        return {
          id: col.id,
          value,
          diff: !isBaseline && value.trim() !== baseValue,
          isBaseline,
        };
      }),
    };
  });
}

/**
 * Context-free side-by-side comparison sheet for 2-3 local instances with
 * baseline pinning and dotted diff highlighting.
 */
export function InstanceCompareSheet({
  open,
  onOpenChange,
  title,
  description,
  selectHint,
  closeLabel,
  pinBaselineLabel,
  baselineLabel,
  differsLabel,
  instances,
  fields,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description: string;
  selectHint: string;
  closeLabel: string;
  pinBaselineLabel: string;
  baselineLabel: string;
  differsLabel: string;
  instances: readonly CompareInstanceColumn[];
  fields: readonly CompareFieldSpec[];
}) {
  const [selectedIds, setSelectedIds] = useState<string[]>(() =>
    instances.slice(0, Math.min(MAX_COMPARE_COLUMNS, instances.length)).map((item) => item.id),
  );
  const [baselineId, setBaselineId] = useState<string | undefined>(() => instances[0]?.id);

  useEffect(() => {
    if (!open) return;
    const validIds = new Set(instances.map((item) => item.id));
    setSelectedIds((current) => {
      const preserved = current.filter((id) => validIds.has(id)).slice(0, MAX_COMPARE_COLUMNS);
      if (preserved.length >= MIN_COMPARE_COLUMNS) return preserved;
      const next = [...preserved];
      for (const item of instances) {
        if (next.length >= Math.min(MAX_COMPARE_COLUMNS, instances.length)) break;
        if (!next.includes(item.id)) next.push(item.id);
      }
      return next;
    });
  }, [open, instances]);

  const activeColumns = selectedIds
    .map((id) => instances.find((item) => item.id === id))
    .filter((item): item is CompareInstanceColumn => Boolean(item));
  const resolvedBaseline = activeColumns.find((col) => col.id === baselineId)?.id ?? activeColumns[0]?.id;
  const rows = computeCompareRows(activeColumns, resolvedBaseline, fields);

  function toggleSelection(id: string) {
    setSelectedIds((current) => {
      if (current.includes(id)) {
        if (current.length <= MIN_COMPARE_COLUMNS) return current;
        return current.filter((entry) => entry !== id);
      }
      if (current.length >= MAX_COMPARE_COLUMNS) return current;
      return [...current, id];
    });
  }

  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      title={title}
      description={description}
      closeLabel={closeLabel}
      className="vx-compare-dialog"
    >
      <span className="vx-fluted-band" aria-hidden="true" />
      <div className="vx-compare-sheet">
        <p className="vx-compare-hint">{selectHint}</p>
        <div className="vx-compare-picker">
          {instances.map((item) => {
            const pressed = selectedIds.includes(item.id);
            const atMinimum = pressed && selectedIds.length <= MIN_COMPARE_COLUMNS;
            const atMaximum = !pressed && selectedIds.length >= MAX_COMPARE_COLUMNS;
            return (
              <button
                key={item.id}
                type="button"
                className="vx-compare-chip"
                aria-pressed={pressed}
                aria-disabled={atMinimum || atMaximum || undefined}
                disabled={atMaximum}
                onClick={() => toggleSelection(item.id)}
              >
                {pressed ? <Check size={14} aria-hidden /> : null}
                {item.name}
              </button>
            );
          })}
        </div>

        <div className="vx-compare-table-wrap">
          <table className="vx-compare-table">
            <thead>
              <tr>
                <th scope="col" />
                {activeColumns.map((col) => {
                  const isBaseline = col.id === resolvedBaseline;
                  return (
                    <th key={col.id} scope="col">
                      <div className="vx-compare-col-head">
                        <span className="vx-compare-col-name" title={col.name}>
                          {col.name}
                        </span>
                        <button
                          type="button"
                          className="vx-compare-pin"
                          aria-pressed={isBaseline}
                          onClick={() => setBaselineId(col.id)}
                        >
                          {isBaseline ? baselineLabel : pinBaselineLabel}
                        </button>
                      </div>
                    </th>
                  );
                })}
              </tr>
            </thead>
            <tbody>
              {rows.map((row) => (
                <tr key={row.key}>
                  <th scope="row">{row.label}</th>
                  {row.cells.map((cell) => (
                    <td
                      key={`${row.key}-${cell.id}`}
                      className="vx-compare-cell"
                      data-baseline={cell.isBaseline ? "true" : undefined}
                      data-diff={cell.diff ? "true" : undefined}
                    >
                      <span className="vx-compare-cell__value">{cell.value}</span>
                      {cell.diff ? <span className="sr-only"> {differsLabel}</span> : null}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </div>
    </Dialog>
  );
}
