// 管理：模型价格。每个模型输入、输出各多少钱（每百万 token），以及货币符号。

import { useState } from "react";
import { type ModelCatalog, type ModelRow, api, errorMessage, modelPath } from "../api";
import { ConfirmDialog, Empty, ErrorBanner, FormError, Loading, PageHeader, Status, useAction, useLoad, useToast } from "../ui";

export function ModelPricesPage() {
  const catalog = useLoad(() => api.get<ModelCatalog>("/api/admin/models"), []);
  const toast = useToast();
  const [clearing, setClearing] = useState<ModelRow | null>(null);
  const data = catalog.data;
  const unpriced = data?.models.filter((m) => !m.price && m.channels.length).length ?? 0;

  return (
    <>
      <PageHeader title="模型价格">
        每次调用的花费 = 输入 token × 输入价格 + 输出 token × 输出价格，价格按每百万 token 填。没设价格的模型按 0
        计费。改了价格只影响以后的调用。
      </PageHeader>

      {catalog.error && <ErrorBanner onRetry={catalog.reload}>{catalog.error}</ErrorBanner>}
      {!data && catalog.loading && <Loading />}
      {data && (
        <>
          <CurrencyForm
            currency={data.currency}
            onSaved={(currency) => {
              toast(`货币符号改成了 ${currency}`);
              catalog.reload();
            }}
          />
          {unpriced > 0 && (
            <div className="banner banner-warn" role="status">
              <Status tone="warn">{unpriced} 个模型还没设价格</Status>
              <span>这些模型的调用会记成 0 元。</span>
            </div>
          )}
          {data.models.length === 0 ? (
            <Empty title="还没有模型">先在「渠道」里给渠道配上模型，模型就会出现在这里。</Empty>
          ) : (
            <div className="sheet table-wrap">
              <table className="table prices-table">
                <thead>
                  <tr>
                    <th>模型</th>
                    <th>由哪些渠道提供</th>
                    <th className="num">输入（每百万 token）</th>
                    <th className="num">输出（每百万 token）</th>
                    <th className="actions-col">
                      <span className="visually-hidden">操作</span>
                    </th>
                  </tr>
                </thead>
                <tbody>
                  {data.models.map((row) => (
                    <PriceRow
                      key={row.model}
                      row={row}
                      currency={data.currency}
                      onSaved={() => {
                        toast(`已保存 ${row.model} 的价格`);
                        catalog.reload();
                      }}
                      onClear={() => setClearing(row)}
                    />
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </>
      )}

      <ConfirmDialog
        open={clearing !== null}
        title="清除价格"
        confirm="清除"
        danger
        onClose={() => setClearing(null)}
        onConfirm={async () => {
          if (!clearing) return;
          await api.delete(`/api/admin/prices/${modelPath(clearing.model)}`);
          toast(`已清除 ${clearing.model} 的价格`);
          catalog.reload();
        }}
      >
        <p>清除 {clearing?.model} 的价格后，以后调用它都记成 0 元。已有的调用记录不变。</p>
      </ConfirmDialog>
    </>
  );
}

function CurrencyForm({ currency, onSaved }: { currency: string; onSaved: (currency: string) => void }) {
  const [value, setValue] = useState(currency);
  const { busy, error, run } = useAction();
  return (
    <form
      className="inline-form"
      onSubmit={async (event) => {
        event.preventDefault();
        const saved = await run(() => api.put<{ currency: string }>("/api/admin/settings", { currency: value }));
        if (saved) onSaved(saved.currency);
      }}
    >
      <label htmlFor="currency">货币符号</label>
      <input id="currency" className="input-short" required maxLength={8} value={value} onChange={(e) => setValue(e.target.value)} />
      <button type="submit" className="button button-small" disabled={busy || value === currency}>
        保存
      </button>
      <span className="field-hint">只改显示，不换算。价格按厂商收费的币种填。</span>
      <FormError error={error} />
    </form>
  );
}

function PriceRow({
  row,
  currency,
  onSaved,
  onClear,
}: {
  row: ModelRow;
  currency: string;
  onSaved: () => void;
  onClear: () => void;
}) {
  const [input, setInput] = useState(row.price ? String(row.price.input_per_mtok) : "");
  const [output, setOutput] = useState(row.price ? String(row.price.output_per_mtok) : "");
  const [error, setError] = useState<string>();
  const [busy, setBusy] = useState(false);
  const changed = input !== (row.price ? String(row.price.input_per_mtok) : "") || output !== (row.price ? String(row.price.output_per_mtok) : "");

  const save = async () => {
    const inputValue = Number(input);
    const outputValue = Number(output);
    if (input.trim() === "" || output.trim() === "" || !Number.isFinite(inputValue) || !Number.isFinite(outputValue)) {
      setError("输入和输出价格都要填数字，免费就填 0");
      return;
    }
    setBusy(true);
    setError(undefined);
    try {
      await api.put(`/api/admin/prices/${modelPath(row.model)}`, { input_per_mtok: inputValue, output_per_mtok: outputValue });
      onSaved();
    } catch (reason) {
      setError(errorMessage(reason));
    } finally {
      setBusy(false);
    }
  };

  return (
    <>
      <tr className={row.channels.length ? undefined : "is-off"}>
        <td>
          <code className="model-name">{row.model}</code>
          {!row.price && row.channels.length > 0 && <span className="cell-note">未设价格</span>}
        </td>
        <td>
          {row.channels.length === 0 ? (
            <span className="muted">没有渠道提供，调用不了</span>
          ) : (
            <ul className="channel-refs">
              {row.channels.map((channel) => (
                <li key={channel.name} className={channel.enabled ? undefined : "is-off"}>
                  {channel.name}
                  <span className="muted">（{channel.upstream}{channel.enabled ? "" : "，渠道已停用"}）</span>
                </li>
              ))}
            </ul>
          )}
        </td>
        <td className="num">
          <PriceInput label={`${row.model} 的输入价格`} currency={currency} value={input} onChange={setInput} onEnter={save} />
        </td>
        <td className="num">
          <PriceInput label={`${row.model} 的输出价格`} currency={currency} value={output} onChange={setOutput} onEnter={save} />
        </td>
        <td className="actions-col">
          <div className="row-actions">
            <button type="button" className="button button-small button-primary" disabled={!changed || busy} onClick={save}>
              {busy ? "保存中" : "保存"}
            </button>
            {row.price && (
              <button type="button" className="link-button link-danger" onClick={onClear}>
                清除
              </button>
            )}
          </div>
        </td>
      </tr>
      {error && (
        <tr className="row-error">
          <td colSpan={5}>
            <FormError error={error} />
          </td>
        </tr>
      )}
    </>
  );
}

function PriceInput({
  label,
  currency,
  value,
  onChange,
  onEnter,
}: {
  label: string;
  currency: string;
  value: string;
  onChange: (value: string) => void;
  onEnter: () => void;
}) {
  return (
    <span className="price-input">
      <span className="price-input-currency" aria-hidden="true">
        {currency}
      </span>
      <input
        aria-label={label}
        inputMode="decimal"
        placeholder="未设"
        value={value}
        onChange={(e) => onChange(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            e.preventDefault();
            onEnter();
          }
        }}
      />
    </span>
  );
}
