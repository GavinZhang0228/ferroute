// 模型：自己能用哪些模型、多少钱，以及接入示例。

import { useState } from "react";
import { type MyModels, api } from "../api";
import { price } from "../format";
import { Link } from "../router";
import { CodeBlock, CopyButton, Empty, ErrorBanner, Loading, PageHeader, Segmented, useLoad } from "../ui";

type Language = "curl" | "python" | "node";

const LANGUAGES: { value: Language; label: string }[] = [
  { value: "curl", label: "curl" },
  { value: "python", label: "Python" },
  { value: "node", label: "Node.js" },
];

export function ModelsPage() {
  const models = useLoad(() => api.get<MyModels>("/api/me/models"), []);
  const [chosen, setChosen] = useState<string>();
  const [language, setLanguage] = useState<Language>("python");
  const baseUrl = `${location.origin}/v1`;
  const list = models.data?.models ?? [];
  const model = chosen ?? list[0]?.model ?? "模型名";
  const currency = models.data?.currency ?? "¥";

  return (
    <>
      <PageHeader title="模型">
        你的账号能调用下面这些模型。价格按每百万 token 计，输入和输出分开算。
      </PageHeader>

      {models.error && <ErrorBanner onRetry={models.reload}>{models.error}</ErrorBanner>}
      {!models.data && models.loading && <Loading />}
      {models.data && list.length === 0 && (
        <Empty title="还没有能用的模型">管理员还没有给你的账号开通模型，或者还没有配置渠道。请联系管理员。</Empty>
      )}
      {list.length > 0 && (
        <div className="sheet table-wrap">
          <table className="table">
            <thead>
              <tr>
                <th>模型</th>
                <th className="num">输入（每百万 token）</th>
                <th className="num">输出（每百万 token）</th>
                <th className="actions-col">
                  <span className="visually-hidden">示例</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {list.map((item) => (
                <tr key={item.model} className={item.model === model ? "is-selected" : undefined}>
                  <td>
                    <code className="model-name">{item.model}</code>
                  </td>
                  <td className="num">{item.price ? price(item.price.input_per_mtok, currency) : "未定价"}</td>
                  <td className="num">{item.price ? price(item.price.output_per_mtok, currency) : "未定价"}</td>
                  <td className="actions-col">
                    {item.model === model ? (
                      <span className="muted">示例用的是这个</span>
                    ) : (
                      <button type="button" className="link-button" onClick={() => setChosen(item.model)}>
                        用在示例里
                      </button>
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}

      <section className="section">
        <div className="section-bar">
          <h2>接入方法</h2>
        </div>
        <p className="prose">
          网关的接口和 OpenAI 的一样，现有的 SDK 和工具改一下地址和密钥就能用。令牌在{" "}
          <Link to="/tokens">令牌</Link> 页新建，创建时只显示一次。
        </p>
        <dl className="connect">
          <div>
            <dt>接口地址</dt>
            <dd>
              <code>{baseUrl}</code>
              <CopyButton text={baseUrl} />
            </dd>
          </div>
          <div>
            <dt>密钥</dt>
            <dd>你的令牌，放在 <code>Authorization: Bearer</code> 请求头里</dd>
          </div>
          <div>
            <dt>模型</dt>
            <dd>
              <code>{model}</code>
            </dd>
          </div>
        </dl>
        <div className="section-bar section-bar-tight">
          <Segmented label="示例语言" value={language} choices={LANGUAGES} onChange={setLanguage} />
        </div>
        <CodeBlock label={LANGUAGES.find((l) => l.value === language)?.label ?? ""} code={example(language, baseUrl, model)} />
        <p className="prose muted">
          示例从环境变量 <code>FERROUTE_TOKEN</code> 读取令牌，先运行 <code>export FERROUTE_TOKEN=你的令牌</code>
          。要流式输出就加上 <code>"stream": true</code>（SDK 里是 <code>stream=True</code>）。有的客户端要求地址不带末尾的{" "}
          <code>/v1</code>，按客户端的说明填。
        </p>
      </section>
    </>
  );
}

function example(language: Language, baseUrl: string, model: string): string {
  switch (language) {
    case "curl":
      return `curl ${baseUrl}/chat/completions \\
  -H "Authorization: Bearer $FERROUTE_TOKEN" \\
  -H "Content-Type: application/json" \\
  -d '{
    "model": "${model}",
    "messages": [{"role": "user", "content": "你好"}]
  }'`;
    case "python":
      return `# pip install openai
import os
from openai import OpenAI

client = OpenAI(base_url="${baseUrl}", api_key=os.environ["FERROUTE_TOKEN"])
reply = client.chat.completions.create(
    model="${model}",
    messages=[{"role": "user", "content": "你好"}],
)
print(reply.choices[0].message.content)`;
    case "node":
      return `// npm install openai
import OpenAI from "openai";

const client = new OpenAI({ baseURL: "${baseUrl}", apiKey: process.env.FERROUTE_TOKEN });
const reply = await client.chat.completions.create({
  model: "${model}",
  messages: [{ role: "user", content: "你好" }],
});
console.log(reply.choices[0].message.content);`;
  }
}
