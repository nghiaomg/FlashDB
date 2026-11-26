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

export function envColor(config: ConnectionConfig): string {
  return config.color || ENV_COLOR[config.env] || ENV_COLOR.local;
}
