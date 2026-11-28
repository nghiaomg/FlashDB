import { environmentLabel } from '@/lib/i18n';
import type { ConnectionConfig, Environment } from '@/types';

export const ENV_ORDER: Environment[] = ['prod', 'staging', 'dev', 'local', 'custom'];

export const ENV_COLOR: Record<string, string> = {
  prod: 'var(--red-9)',
  staging: 'var(--amber-9)',
  dev: 'var(--green-9)',
  local: 'var(--gray-9)',
  custom: 'var(--indigo-9)',
};

export function envLabel(config: ConnectionConfig): string {
  return config.envLabel || environmentLabel(config.env);
}

const HEX_COLOR = /^#[0-9a-fA-F]{3,8}$/;

/** Returns a persisted color only when it is a plain hex value; never interpolate arbitrary CSS. */
export function safeHexColor(value: unknown): string | undefined {
  return typeof value === 'string' && HEX_COLOR.test(value) ? value : undefined;
}

export function envColor(config: ConnectionConfig): string {
  return safeHexColor(config.color) ?? ENV_COLOR[config.env] ?? ENV_COLOR.local;
}
