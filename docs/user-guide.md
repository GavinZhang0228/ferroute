# Ferroute 使用说明

Ferroute 是公司内部的大模型接口：用一个地址、一个令牌，就能调用 DeepSeek、通义千问等多家的模型。

## 开始用

管理员会给你一个网页地址（比如 `https://ai.example.com`）和账号密码。用浏览器打开登录：

1. 点「改密码」，换成自己的密码。
2. 到「令牌」页新建一个令牌。令牌是 `sk-` 开头的一串字符，相当于调用接口的密码，**只在创建时显示一次**，请马上复制保存。不要发给别人，不要提交到代码仓库；泄露了就在网页上停用或删掉，再建一个新的。
3. 到「模型」页看能用哪些模型、多少钱，页面下面有复制就能用的接入示例。

建议每个项目或每台机器用一个单独的令牌，出了问题可以单独停用，用量也能分开看。

在网页上还能看到：

- **概览**：这个月花了多少、每天的用量、按模型和令牌分开的合计。
- **调用记录**：每一次调用的时间、模型、token 数、花费和耗时，出错的调用能看到错误信息。

接口地址是网页地址后面加 `/v1`，比如 `https://ai.example.com/v1`。

## 有哪些模型

```bash
curl https://ai.example.com/v1/models -H "Authorization: Bearer 你的令牌"
```

模型名形如 `deepseek/deepseek-flash`、`qwen/qwen-plus`，调用时就用这个名字。

## 在客户端里用

任何支持"OpenAI 兼容接口"或"自定义 OpenAI 地址"的聊天客户端、编辑器插件都能用：

- API 地址（Base URL）：填接口地址
- API Key：填你的令牌
- 模型：填上面列出的模型名

有的客户端要求地址不带末尾的 `/v1`，按客户端的说明填。

## 在代码里用

Python（官方 `openai` 库）：

```python
from openai import OpenAI

client = OpenAI(base_url="https://ai.example.com/v1", api_key="你的令牌")
reply = client.chat.completions.create(
    model="deepseek/deepseek-flash",
    messages=[{"role": "user", "content": "你好"}],
)
print(reply.choices[0].message.content)
```

Node.js（官方 `openai` 库）：

```js
import OpenAI from "openai";

const client = new OpenAI({ baseURL: "https://ai.example.com/v1", apiKey: process.env.FERROUTE_TOKEN });
const reply = await client.chat.completions.create({
  model: "deepseek/deepseek-flash",
  messages: [{ role: "user", content: "你好" }],
});
console.log(reply.choices[0].message.content);
```

流式输出、多轮对话、图片输入等参数，和 OpenAI 的写法一样（前提是模型本身支持），Ferroute 会原样转给厂商。

## 思考模式（DeepSeek）

DeepSeek 的模型默认先思考、再回答：思考过程在返回结果的 `reasoning_content` 里，正式回答在 `content` 里。思考让回答更准，但会慢一些，思考的内容也按输出 token 计费。

简单的问题可以关掉思考，在请求里加上 `"thinking": {"type": "disabled"}`。用 Python 的 `openai` 库时这样写：

```python
reply = client.chat.completions.create(
    model="deepseek/deepseek-flash",
    messages=[{"role": "user", "content": "你好"}],
    extra_body={"thinking": {"type": "disabled"}},
)
```

开着思考调用工具（tools）时，之后的每次请求都要把之前返回的 `reasoning_content` 原样带上，否则会报 400 错误。编程插件、Agent 工具如果做不到，可以在它的自定义参数里关掉思考。

## 需要知道的

- 目前只支持对话接口（chat completions），向量（embeddings）、生成图片、语音还不支持。
- 一次请求的大小有上限（默认 32MB，以管理员的设置为准），图片太大请先压缩。
- 同一个模型配了多个渠道时，一家临时出问题会自动换到另一家。
- 每次调用会记录谁、什么时间、用了哪个模型、多少 token、花了多少钱。Ferroute 不保存对话内容，但内容会发给对应的模型厂商处理，涉及公司机密的内容请按公司的数据安全规定来。
- 调用出错时，先在「调用记录」里点开那一行看错误信息；要找管理员的话，把错误信息和响应头里的 `x-request-id`（调用记录里叫"请求 ID"）一起发过去。
