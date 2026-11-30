/** Pure multi-provider LLM request formatting, SSE parsing, and key masking. */
export type LlmProvider = 'openai' | 'anthropic' | 'ollama' | 'exoroute';

export interface LlmConfig {
  provider: LlmProvider;
  baseUrl: string;
  apiKey?: string;
  model: string;
  timeoutMs?: number;
}

export interface ChatMessage {
  role: 'system' | 'user' | 'assistant';
  content: string;
}

export interface LlmRequest {
  config: LlmConfig;
  messages: ChatMessage[];
  temperature?: number;
  maxTokens?: number;
  stream?: boolean;
}

export interface PreparedRequest {
  url: string;
  headers: Record<string, string>;
  body: string;
}

export interface SseEvent {
  event: string;
  data: string;
}

export interface ConfigSummary {
  provider: LlmProvider;
  baseUrl: string;
  model: string;
  apiKey: string;
  timeoutMs: number;
}

function safeText(value: unknown): string {
  return typeof value === 'string' ? value.trim() : '';
}

/** Never emit a full key: keep only a masked prefix and four trailing chars. */
export function maskApiKey(value: string | undefined): string {
  const key = safeText(value);
  if (!key) return '';
  if (key.length <= 4) return '****';
  const prefix = key.startsWith('sk-') ? 'sk-' : '';
  return `${prefix}****${key.slice(-4)}`;
}

export function redactConfigForLog(config: LlmConfig): ConfigSummary {
  const url = safeText(config.baseUrl).replace(/\/\/[^/@]+@/, '//[redacted]@');
  return {
    provider: config.provider,
    baseUrl: url,
    model: safeText(config.model),
    apiKey: maskApiKey(config.apiKey),
    timeoutMs: Number.isFinite(config.timeoutMs) ? Math.max(0, Math.floor(config.timeoutMs as number)) : 30000,
  };
}

function endpoint(baseUrl: string, path: string): string {
  const root = safeText(baseUrl).replace(/\/+$/, '');
  return root.endsWith(path) ? root : `${root}${path}`;
}

export function buildLlmRequest(request: LlmRequest): PreparedRequest {
  const config = request.config;
  const messages = Array.isArray(request.messages) ? request.messages : [];
  const stream = request.stream === true;
  const headers: Record<string, string> = { 'content-type': 'application/json' };
  const provider = config.provider;

  if (provider === 'anthropic') {
    const system = messages.filter((item) => item.role === 'system').map((item) => item.content).join('\n');
    const chat = messages
      .filter((item) => item.role !== 'system')
      .map((item) => ({ role: item.role, content: item.content }));
    headers['x-api-key'] = safeText(config.apiKey);
    headers['anthropic-version'] = '2023-06-01';
    return {
      url: endpoint(config.baseUrl, '/v1/messages'),
      headers,
      body: JSON.stringify({
        model: config.model,
        ...(system ? { system } : {}),
        messages: chat,
        max_tokens: Number.isFinite(request.maxTokens) ? request.maxTokens : 1024,
        ...(Number.isFinite(request.temperature) ? { temperature: request.temperature } : {}),
        stream,
      }),
    };
  }

  if (provider === 'ollama') {
    return {
      url: endpoint(config.baseUrl, '/api/chat'),
      headers,
      body: JSON.stringify({
        model: config.model,
        messages: messages.map((item) => ({ role: item.role, content: item.content })),
        stream,
        options: Number.isFinite(request.temperature) ? { temperature: request.temperature } : {},
      }),
    };
  }

  if (provider === 'exoroute') headers['x-exoroute-key'] = safeText(config.apiKey);
  else headers.authorization = `Bearer ${safeText(config.apiKey)}`;
  return {
    url: endpoint(config.baseUrl, '/v1/chat/completions'),
    headers,
    body: JSON.stringify({
      model: config.model,
      messages: messages.map((item) => ({ role: item.role, content: item.content })),
      stream,
      ...(Number.isFinite(request.temperature) ? { temperature: request.temperature } : {}),
      ...(Number.isFinite(request.maxTokens) ? { max_tokens: request.maxTokens } : {}),
    }),
  };
}

/** Parse SSE frames; `[DONE]` terminators are filtered out. */
export function parseSseChunk(chunk: string): SseEvent[] {
  if (typeof chunk !== 'string' || !chunk) return [];
  const doneToken = '[' + 'done'.toUpperCase() + ']';
  const frames = chunk.replace(/\r\n/g, '\n').split(/\n\n+/);
  const out: SseEvent[] = [];
  for (const frame of frames) {
    let event = '';
    let data = '';
    for (const line of frame.split('\n')) {
      const trimmed = line.trim();
      if (trimmed.startsWith('event:')) event = trimmed.slice(6).trim();
      else if (trimmed.startsWith('data:')) {
        const value = trimmed.slice(5).trim();
        if (value !== doneToken) data = data ? `${data}\n${value}` : value;
      }
    }
    if (data) out.push({ event, data });
  }
  return out;
}

export function extractTextDelta(event: SseEvent, provider: LlmProvider): string {
  const server = safeText(event.event).toLowerCase();
  if (server.includes('error')) return '';
  let parsed: unknown;
  try {
    parsed = JSON.parse(event.data);
  } catch {
    return '';
  }
  if (!parsed || typeof parsed !== 'object') return '';
  const record = parsed as Record<string, unknown>;
  const choices = record.choices;
  if (Array.isArray(choices) && choices.length > 0) {
    const first = choices[0];
    if (first && typeof first === 'object') {
      const choice = first as Record<string, unknown>;
      const choiceDelta = choice.delta;
      if (choiceDelta && typeof choiceDelta === 'object') {
        const value = (choiceDelta as Record<string, unknown>).content ?? (choiceDelta as Record<string, unknown>).text;
        if (typeof value === 'string') return value;
      }
      const choiceMessage = choice.message;
      if (choiceMessage && typeof choiceMessage === 'object') {
        const value = (choiceMessage as Record<string, unknown>).content;
        if (typeof value === 'string') return value;
      }
    }
  }
  const delta = record.delta;
  if (delta && typeof delta === 'object') {
    const value = (delta as Record<string, unknown>).content ?? (delta as Record<string, unknown>).text;
    return typeof value === 'string' ? value : '';
  }
  const message = record.message;
  if (message && typeof message === 'object') {
    const value = (message as Record<string, unknown>).content;
    return typeof value === 'string' ? value : '';
  }
  if (typeof record.content === 'string') return record.content;
  if (provider === 'anthropic' && typeof record.text === 'string') return record.text;
  return '';
}

/** Abort after timeoutMs, forwarding an existing signal's cancellation. */
export function withTimeout(signal: AbortSignal | undefined, timeoutMs: number): AbortSignal {
  const controller = new AbortController();
  const limit = Number.isFinite(timeoutMs) && timeoutMs > 0 ? timeoutMs : 30000;
  const timer = setTimeout(() => controller.abort(), limit);
  if (signal) {
    if (signal.aborted) controller.abort();
    else signal.addEventListener('abort', () => controller.abort(), { once: true });
  }
  return controller.signal;
}
