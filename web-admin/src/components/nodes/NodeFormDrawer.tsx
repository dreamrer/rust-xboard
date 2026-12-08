import { zodResolver } from '@hookform/resolvers/zod';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { KeyRound, Sparkles } from 'lucide-react';
import { useEffect } from 'react';
import { useForm } from 'react-hook-form';
import { z } from 'zod';
import {
  ApiRequestError,
  adminPathParams,
  apiClient,
  type Schemas,
  unwrapEnvelope,
} from '@/api/client';
import { Button } from '@/components/ui/button';
import { Checkbox, Switch } from '@/components/ui/controls';
import {
  Dialog,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DrawerContent,
} from '@/components/ui/dialog';
import { FormSelect, Input, Textarea } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { generateRandomHex, generateRealityKeyPair } from '@/lib/x25519';
import { useToast } from '@/providers/toast';
import { Glass } from "glisse";


const DEFAULT_ANYTLS_PADDING = [
  'stop=8',
  '0=30-30',
  '1=100-400',
  '2=400-500,c,500-1000,c,500-1000,c,500-1000,c,500-1000',
  '3=9-9,500-1000',
  '4=500-1000',
  '5=500-1000',
  '6=500-1000',
  '7=500-1000',
].join('\n');

export const SUPPORTED_NODE_PROTOCOLS = [
  { value: 'vless', label: 'VLESS (含 Reality / Vision)' },
  { value: 'hysteria', label: 'Hysteria2 / Hysteria' },
  { value: 'shadowsocks', label: 'Shadowsocks (含 SS2022)' },
  { value: 'trojan', label: 'Trojan (含 Reality)' },
  { value: 'vmess', label: 'VMess' },
  { value: 'tuic', label: 'TUIC v5 / v4' },
  { value: 'anytls', label: 'AnyTLS' },
] as const;

const nodeFormSchema = z.object({
  serverType: z.enum([
    'shadowsocks',
    'vmess',
    'vless',
    'trojan',
    'hysteria',
    'tuic',
    'anytls',
  ]),
  name: z.string().trim().min(1, '请输入节点名称'),
  code: z.string().trim(),
  host: z.string().trim().min(1, '请输入连接地址'),
  port: z.string().trim().min(1, '请输入连接端口或端口段'),
  serverPort: z.coerce.number<number>().int().min(1, '监听端口范围 1-65535').max(65535),
  rate: z.string().trim().min(1, '请输入计费倍率'),
  tagsText: z.string(),
  parentId: z.string(),
  machineId: z.string(),
  groupIds: z.array(z.number()),
  routeIds: z.array(z.number()),
  show: z.boolean(),
  enabled: z.boolean(),

  // Transport (VMess / VLESS / Trojan)
  network: z.string(),
  wsPath: z.string(),
  wsHost: z.string(),
  grpcServiceName: z.string(),
  xhttpMode: z.string(),
  xhttpExtraText: z.string(),

  // Shadowsocks specific
  ssCipher: z.string(),
  ssPlugin: z.string(),
  ssPluginOpts: z.string(),

  // VLESS specific (Flow & Xray v26 Post-Quantum VLESS Encryption)
  vlessFlow: z.string(),
  vlessEncryptionEnabled: z.boolean(),
  vlessEncryption: z.string(),
  vlessDecryption: z.string(),

  // TLS / Reality / ECH / uTLS
  tlsMode: z.coerce.number<number>().int(),
  tlsServerName: z.string(),
  tlsAllowInsecure: z.boolean(),
  tlsAlpnText: z.string(),
  utlsEnabled: z.boolean(),
  utlsFingerprint: z.string(),

  echEnabled: z.boolean(),
  echPublicName: z.string(),
  echConfig: z.string(),
  echKey: z.string(),

  realityServerName: z.string(),
  realityServerPort: z.coerce.number<number>().int(),
  realityPrivateKey: z.string(),
  realityPublicKey: z.string(),
  realityShortId: z.string(),
  realitySpiderX: z.string(),
  realityMldsa65Seed: z.string(),
  realityMldsa65Verify: z.string(),
  realitySupportX25519Mlkem768: z.boolean(),

  // Xray v26 Finalmask & Node Custom Outbounds / Routes (JSON)
  finalmaskText: z.string(),
  customOutboundsText: z.string(),
  customRoutesText: z.string(),

  // Hysteria2 specific
  hyVersion: z.coerce.number<number>().int(),
  hyUpMbps: z.coerce.number<number>().int().min(0),
  hyDownMbps: z.coerce.number<number>().int().min(0),
  hyHopInterval: z.coerce.number<number>().int().min(0),
  hyObfsOpen: z.boolean(),
  hyObfsPassword: z.string(),

  // TUIC specific
  tuicVersion: z.coerce.number<number>().int(),
  tuicCongestion: z.string(),
  tuicUdpRelayMode: z.string(),

  // AnyTLS specific
  anytlsPaddingText: z.string(),
});

type NodeFormValues = z.infer<typeof nodeFormSchema>;

function readObj(val: unknown): Record<string, unknown> {
  return typeof val === 'object' && val !== null && !Array.isArray(val)
    ? (val as Record<string, unknown>)
    : {};
}

function readStr(obj: Record<string, unknown>, key: string, fallback = ''): string {
  const v = obj[key];
  if (typeof v === 'string') return v;
  if (typeof v === 'number') return String(v);
  return fallback;
}

function readNum(obj: Record<string, unknown>, key: string, fallback: number): number {
  const v = obj[key];
  if (typeof v === 'number' && Number.isFinite(v)) return v;
  if (typeof v === 'string') {
    const parsed = Number.parseInt(v, 10);
    if (Number.isFinite(parsed)) return parsed;
  }
  return fallback;
}

function readBool(obj: Record<string, unknown>, key: string, fallback = false): boolean {
  const v = obj[key];
  if (typeof v === 'boolean') return v;
  if (v === 1 || v === '1' || v === 'true') return true;
  if (v === 0 || v === '0' || v === 'false') return false;
  return fallback;
}

function formatOptionalJson(val: unknown): string {
  if (val === null || val === undefined) return '';
  if (typeof val === 'string') return val.trim();
  if (Array.isArray(val) && val.length === 0) return '';
  if (typeof val === 'object' && Object.keys(val as Record<string, unknown>).length === 0) return '';
  try {
    return JSON.stringify(val, null, 2);
  } catch {
    return '';
  }
}

function parseOptionalJson(
  raw: string,
  label: string,
  expectedType: 'object' | 'array',
): unknown | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(trimmed);
  } catch {
    throw new Error(`${label} 必须是合法的 JSON 格式`);
  }
  if (expectedType === 'array') {
    if (!Array.isArray(parsed)) {
      throw new Error(`${label} 必须是 JSON 数组（例如 [...]）`);
    }
    return parsed;
  }
  if (typeof parsed !== 'object' || parsed === null || Array.isArray(parsed)) {
    throw new Error(`${label} 必须是 JSON 对象（例如 {...}），不能是数组或基础类型`);
  }
  return parsed;
}

function stripHostHeader(headersVal: unknown): Record<string, unknown> | undefined {
  const nextHeaders: Record<string, unknown> = {};
  for (const [k, val] of Object.entries(readObj(headersVal))) {
    if (k.toLowerCase() !== 'host') {
      nextHeaders[k] = val;
    }
  }
  return Object.keys(nextHeaders).length > 0 ? nextHeaders : undefined;
}

function splitRealityDestHostPort(raw: string): { host: string; port: number | null } {
  const s = raw.trim();
  if (!s) return { host: '', port: null };
  if (s.startsWith('[')) {
    const closeIdx = s.indexOf(']');
    if (closeIdx > 0) {
      const host = s.slice(0, closeIdx + 1);
      const after = s.slice(closeIdx + 1);
      if (after.startsWith(':')) {
        const parsed = Number.parseInt(after.slice(1), 10);
        if (Number.isFinite(parsed) && parsed >= 1 && parsed <= 65535) {
          return { host, port: parsed };
        }
      }
      return { host, port: null };
    }
  }
  const lastColon = s.lastIndexOf(':');
  if (lastColon > 0 && s.indexOf(':') === lastColon) {
    const parsed = Number.parseInt(s.slice(lastColon + 1), 10);
    if (Number.isFinite(parsed) && parsed >= 1 && parsed <= 65535) {
      return { host: s.slice(0, lastColon).trim(), port: parsed };
    }
  }
  return { host: s, port: null };
}

function readTransportHost(
  netSettings: Record<string, unknown>,
  netHeaders: Record<string, unknown>,
  network: string,
): string {
  const hostFromArray = Array.isArray(netSettings.host)
    ? netSettings.host.find((item): item is string => typeof item === 'string' && item.trim().length > 0)?.trim() ?? ''
    : '';
  const hostDirect = readStr(netSettings, 'host', '') || hostFromArray;
  const hostHeader = readStr(netHeaders, 'Host', readStr(netHeaders, 'host', ''));
  if (network === 'xhttp' || network === 'h2') {
    return hostDirect || hostHeader;
  }
  return hostHeader || hostDirect;
}

function resolveExistingRealitySettings(
  ps: Record<string, unknown>,
  defaultTlsMode: number,
): Record<string, unknown> {
  const rawRealitySettings = readObj(ps.reality_settings);
  if (Object.keys(rawRealitySettings).length > 0) {
    return rawRealitySettings;
  }
  const parsedTlsMode = readNum(ps, 'tls', defaultTlsMode);
  return parsedTlsMode === 2 ? readObj(ps.tls_settings) : {};
}

function buildDefaultValues(node: Schemas['AdminServerDto'] | null): NodeFormValues {
  if (!node) {
    return {
      serverType: 'vless',
      name: '',
      code: '',
      host: '',
      port: '443',
      serverPort: 443,
      rate: '1',
      tagsText: '',
      parentId: '',
      machineId: '',
      groupIds: [],
      routeIds: [],
      show: true,
      enabled: true,
      network: 'tcp',
      wsPath: '/',
      wsHost: '',
      grpcServiceName: 'grpc',
      xhttpMode: 'auto',
      xhttpExtraText: '',
      ssCipher: '2022-blake3-aes-128-gcm',
      ssPlugin: '',
      ssPluginOpts: '',
      vlessFlow: 'xtls-rprx-vision',
      vlessEncryptionEnabled: false,
      vlessEncryption: '',
      vlessDecryption: '',
      tlsMode: 2,
      tlsServerName: '',
      tlsAllowInsecure: false,
      tlsAlpnText: 'h2,http/1.1',
      utlsEnabled: true,
      utlsFingerprint: 'chrome',
      echEnabled: false,
      echPublicName: '',
      echConfig: '',
      echKey: '',
      realityServerName: 'www.microsoft.com',
      realityServerPort: 443,
      realityPrivateKey: '',
      realityPublicKey: '',
      realityShortId: '',
      realitySpiderX: '/',
      realityMldsa65Seed: '',
      realityMldsa65Verify: '',
      realitySupportX25519Mlkem768: false,
      finalmaskText: '',
      customOutboundsText: '',
      customRoutesText: '',
      hyVersion: 2,
      hyUpMbps: 200,
      hyDownMbps: 200,
      hyHopInterval: 30,
      hyObfsOpen: false,
      hyObfsPassword: '',
      tuicVersion: 5,
      tuicCongestion: 'bbr',
      tuicUdpRelayMode: 'native',
      anytlsPaddingText: DEFAULT_ANYTLS_PADDING,
    };
  }

  const ps = readObj(node.protocol_settings);
  const netSettings = readObj(ps.network_settings);
  const netHeaders = readObj(netSettings.headers);
  const tlsSettings = readObj(ps.tls_settings);
  const tlsObj = readObj(ps.tls);
  // Fall back to `tls_settings` for legacy/external REALITY nodes that store REALITY keys there
  const realitySettings = resolveExistingRealitySettings(ps, node.type === 'trojan' ? 1 : 0);
  const encryptionObj = readObj(ps.encryption);
  const utlsObj = readObj(ps.utls);
  const echObj = readObj(tlsSettings.ech ?? tlsObj.ech);
  const bwObj = readObj(ps.bandwidth);
  const obfsObj = readObj(ps.obfs);

  const normalizedType = SUPPORTED_NODE_PROTOCOLS.some((p) => p.value === node.type)
    ? (node.type as NodeFormValues['serverType'])
    : 'vless';

  const parsedGroupIds = node.group_ids
    .map((g) => (typeof g === 'number' ? g : Number.parseInt(String(g), 10)))
    .filter((n) => Number.isFinite(n));

  const alpnArr = Array.isArray(tlsSettings.alpn)
    ? tlsSettings.alpn
    : Array.isArray(tlsObj.alpn)
      ? tlsObj.alpn
      : Array.isArray(ps.alpn)
        ? ps.alpn
        : [];

  const paddingArr = Array.isArray(ps.padding_scheme)
    ? ps.padding_scheme.map(String).join('\n')
    : DEFAULT_ANYTLS_PADDING;

  const networkVal = readStr(ps, 'network', 'tcp');

  return {
    serverType: normalizedType,
    name: node.name,
    code: node.code ?? '',
    host: node.host,
    port: node.port,
    serverPort: node.server_port,
    rate: node.rate,
    tagsText: node.tags.join(', '),
    parentId: node.parent_id ? String(node.parent_id) : '',
    machineId: node.machine_id ? String(node.machine_id) : '',
    groupIds: parsedGroupIds,
    routeIds: node.route_ids,
    show: node.show,
    enabled: node.enabled,
    network: networkVal,
    wsPath: readStr(netSettings, 'path', '/'),
    wsHost: readTransportHost(netSettings, netHeaders, networkVal),
    grpcServiceName: readStr(netSettings, 'serviceName', 'grpc'),
    xhttpMode: readStr(netSettings, 'mode', 'auto'),
    xhttpExtraText: formatOptionalJson(netSettings.extra),
    ssCipher: readStr(ps, 'cipher', '2022-blake3-aes-128-gcm'),
    ssPlugin: readStr(ps, 'plugin', ''),
    ssPluginOpts: readStr(ps, 'plugin_opts', ''),
    vlessFlow: readStr(ps, 'flow', ''),
    vlessEncryptionEnabled: readBool(encryptionObj, 'enabled', false),
    vlessEncryption: readStr(encryptionObj, 'encryption', ''),
    vlessDecryption: readStr(encryptionObj, 'decryption', ''),
    tlsMode: readNum(ps, 'tls', normalizedType === 'trojan' ? 1 : 0),
    tlsServerName: readStr(tlsSettings, 'server_name', readStr(tlsObj, 'server_name', '')),
    tlsAllowInsecure: readBool(
      tlsSettings,
      'allow_insecure',
      readBool(tlsObj, 'allow_insecure', false),
    ),
    tlsAlpnText: alpnArr.length > 0 ? alpnArr.map(String).join(',') : 'h2,http/1.1',
    utlsEnabled: readBool(utlsObj, 'enabled', false),
    utlsFingerprint: readStr(utlsObj, 'fingerprint', 'chrome'),
    echEnabled: readBool(echObj, 'enabled', false),
    echPublicName: '',
    echConfig: readStr(echObj, 'config', ''),
    echKey: readStr(echObj, 'key', ''),
    realityServerName: readStr(realitySettings, 'server_name', 'www.microsoft.com'),
    realityServerPort: (() => {
      const destParsed = splitRealityDestHostPort(readStr(realitySettings, 'dest', ''));
      if (destParsed.port !== null) {
        return destParsed.port;
      }
      return readNum(realitySettings, 'server_port', 443);
    })(),
    realityPrivateKey: readStr(realitySettings, 'private_key', ''),
    realityPublicKey: readStr(realitySettings, 'public_key', ''),
    realityShortId: readStr(realitySettings, 'short_id', ''),
    realitySpiderX: readStr(realitySettings, 'spider_x', readStr(realitySettings, 'spiderX', '/')),
    realityMldsa65Seed: readStr(
      realitySettings,
      'mldsa65Seed',
      readStr(realitySettings, 'mldsa65_seed', ''),
    ),
    realityMldsa65Verify: readStr(
      realitySettings,
      'mldsa65Verify',
      readStr(realitySettings, 'mldsa65_verify', readStr(realitySettings, 'pqv', '')),
    ),
    realitySupportX25519Mlkem768: readBool(
      realitySettings,
      'support_x25519mlkem768',
      readBool(realitySettings, 'support-x25519mlkem768', false),
    ),
    finalmaskText: formatOptionalJson(ps.finalmask),
    customOutboundsText: formatOptionalJson(node.custom_outbounds),
    customRoutesText: formatOptionalJson(node.custom_routes),
    hyVersion: readNum(ps, 'version', 2),
    hyUpMbps: readNum(bwObj, 'up', 200),
    hyDownMbps: readNum(bwObj, 'down', 200),
    hyHopInterval: readNum(ps, 'hop_interval', 30),
    hyObfsOpen: readBool(obfsObj, 'open', false),
    hyObfsPassword: readStr(obfsObj, 'password', ''),
    tuicVersion: readNum(ps, 'version', 5),
    tuicCongestion: readStr(ps, 'congestion_control', 'bbr'),
    tuicUdpRelayMode: readStr(ps, 'udp_relay_mode', 'native'),
    anytlsPaddingText: paddingArr,
  };
}

function serializeProtocolSettings(
  v: NodeFormValues,
  existingProtocolSettings: unknown,
  preserveExisting: boolean,
): Record<string, unknown> {
  const base: Record<string, unknown> = preserveExisting
    ? { ...readObj(existingProtocolSettings) }
    : {};
  const existingNetSettings = preserveExisting ? readObj(base.network_settings) : {};
  const existingTlsSettings = preserveExisting ? readObj(base.tls_settings) : {};
  const existingTlsObj = preserveExisting ? readObj(base.tls) : {};
  const existingReality = preserveExisting
    ? resolveExistingRealitySettings(base, v.serverType === 'trojan' ? 1 : 0)
    : {};
  const existingEncryption = preserveExisting ? readObj(base.encryption) : {};
  const existingUtls = preserveExisting ? readObj(base.utls) : {};
  const existingBw = preserveExisting ? readObj(base.bandwidth) : {};
  const existingObfs = preserveExisting ? readObj(base.obfs) : {};

  const alpn = v.tlsAlpnText
    .split(',')
    .map((s) => s.trim())
    .filter(Boolean);

  const parsedFinalmask = parseOptionalJson(v.finalmaskText, 'Finalmask 配置', 'object');
  const preservedTlsSettings =
    preserveExisting && base.tls_settings !== undefined ? base.tls_settings : null;
  const preservedRealitySettings =
    preserveExisting && base.reality_settings !== undefined ? base.reality_settings : null;

  const buildTransportSettings = () => {
    const netBase =
      preserveExisting && readStr(base, 'network', '') === v.network
        ? { ...existingNetSettings }
        : {};
    if (v.network === 'xhttp') {
      const parsedExtra = parseOptionalJson(v.xhttpExtraText, 'XHTTP extra 配置', 'object');
      if (parsedExtra !== null) {
        const extraHeaders = readObj((parsedExtra as Record<string, unknown>).headers);
        if (Object.keys(extraHeaders).some((k) => k.toLowerCase() === 'host')) {
          throw new Error('XHTTP extra.headers 不能包含 Host 字段，请使用上方伪装域名 (Host)');
        }
      }
      const next: Record<string, unknown> = {
        ...netBase,
        path: v.wsPath.trim() || '/',
        mode: v.xhttpMode.trim() || 'auto',
      };
      // Xray XHTTP uses top-level `host` and forbids `Host` inside `headers`; strip stale `headers.Host`
      const cleanedHeaders = stripHostHeader(netBase.headers);
      if (cleanedHeaders) {
        next.headers = cleanedHeaders;
      } else {
        delete next.headers;
      }
      if (v.wsHost.trim()) {
        next.host = v.wsHost.trim();
      } else {
        delete next.host;
      }
      if (parsedExtra !== null) {
        next.extra = parsedExtra;
      } else {
        delete next.extra;
      }
      return next;
    }
    if (v.network === 'ws' || v.network === 'httpupgrade') {
      const next: Record<string, unknown> = {
        ...netBase,
        path: v.wsPath.trim() || '/',
      };
      const cleanedHeaders = stripHostHeader(netBase.headers);
      if (v.wsHost.trim()) {
        next.headers = { ...(cleanedHeaders ?? {}), Host: v.wsHost.trim() };
        next.host = v.wsHost.trim();
      } else {
        delete next.host;
        if (cleanedHeaders) {
          next.headers = cleanedHeaders;
        } else {
          delete next.headers;
        }
      }
      return next;
    }
    if (v.network === 'grpc') {
      return {
        ...netBase,
        serviceName: v.grpcServiceName.trim() || 'grpc',
      };
    }
    if (v.network === 'h2') {
      const next: Record<string, unknown> = {
        ...netBase,
        path: v.wsPath.trim() || '/',
      };
      const cleanedHeaders = stripHostHeader(netBase.headers);
      if (cleanedHeaders) {
        next.headers = cleanedHeaders;
      } else {
        delete next.headers;
      }
      if (v.wsHost.trim()) {
        next.host = [v.wsHost.trim()];
      } else {
        delete next.host;
      }
      return next;
    }
    return netBase;
  };

  const buildRealityBlock = () => {
    const next: Record<string, unknown> = {
      ...existingReality,
      server_name: v.realityServerName.trim(),
      server_port: v.realityServerPort,
      private_key: v.realityPrivateKey.trim(),
      public_key: v.realityPublicKey.trim(),
      short_id: v.realityShortId.trim(),
      allow_insecure: readBool(existingReality, 'allow_insecure', false),
    };
    // Keep any preserved legacy `dest` port in sync with `server_port` so editing an old node
    // neither loses its original target port nor ignores deliberate port changes.
    if (typeof next.dest === 'string' && next.dest.trim().length > 0) {
      const parsedDest = splitRealityDestHostPort(next.dest);
      if (parsedDest.host) {
        next.dest = parsedDest.port !== null ? `${parsedDest.host}:${v.realityServerPort}` : parsedDest.host;
      }
    }
    const spiderX = v.realitySpiderX.trim();
    if (spiderX) {
      next.spider_x = spiderX;
    } else {
      delete next.spider_x;
    }
    const seed = v.realityMldsa65Seed.trim();
    if (seed) {
      next.mldsa65Seed = seed;
    } else {
      delete next.mldsa65Seed;
      delete next.mldsa65_seed;
    }
    const verify = v.realityMldsa65Verify.trim();
    if (verify) {
      next.mldsa65Verify = verify;
    } else {
      delete next.mldsa65Verify;
      delete next.mldsa65_verify;
      delete next.pqv;
    }
    if (v.realitySupportX25519Mlkem768) {
      next.support_x25519mlkem768 = true;
      delete next['support-x25519mlkem768'];
    } else {
      delete next.support_x25519mlkem768;
      delete next['support-x25519mlkem768'];
    }
    return next;
  };

  const buildEchBlock = (prevEch: unknown) =>
    v.echEnabled
      ? {
          ...readObj(prevEch),
          enabled: true,
          config: v.echConfig.trim(),
          key: v.echKey.trim(),
        }
      : { ...readObj(prevEch), enabled: false };

  const applyFinalmask = (target: Record<string, unknown>) => {
    if (parsedFinalmask !== null) {
      target.finalmask = parsedFinalmask;
    } else {
      delete target.finalmask;
    }
    return target;
  };

  switch (v.serverType) {
    case 'shadowsocks':
      return applyFinalmask({
        ...base,
        cipher: v.ssCipher,
        plugin: v.ssPlugin || null,
        plugin_opts: v.ssPlugin ? v.ssPluginOpts.trim() : null,
      });

    case 'vmess': {
      const tls = v.tlsMode === 1 ? 1 : 0;
      return applyFinalmask({
        ...base,
        network: v.network,
        network_settings: buildTransportSettings(),
        tls,
        tls_settings:
          tls === 1
            ? {
                ...existingTlsSettings,
                server_name: v.tlsServerName.trim(),
                allow_insecure: v.tlsAllowInsecure,
                alpn,
                ech: buildEchBlock(existingTlsSettings.ech),
              }
            : preservedTlsSettings,
        utls: {
          ...existingUtls,
          enabled: v.utlsEnabled,
          fingerprint: v.utlsFingerprint,
        },
      });
    }

    case 'vless': {
      const encBlock: Record<string, unknown> = {
        ...existingEncryption,
        enabled: v.vlessEncryptionEnabled,
      };
      if (v.vlessEncryptionEnabled) {
        encBlock.encryption = v.vlessEncryption.trim() || 'none';
        encBlock.decryption = v.vlessDecryption.trim() || 'none';
      } else {
        encBlock.encryption = v.vlessEncryption.trim();
        encBlock.decryption = v.vlessDecryption.trim();
      }
      return applyFinalmask({
        ...base,
        network: v.network,
        network_settings: buildTransportSettings(),
        flow: v.vlessFlow || null,
        encryption: encBlock,
        tls: v.tlsMode,
        tls_settings:
          v.tlsMode === 1
            ? {
                ...existingTlsSettings,
                server_name: v.tlsServerName.trim(),
                allow_insecure: v.tlsAllowInsecure,
                alpn,
                ech: buildEchBlock(existingTlsSettings.ech),
              }
            : preservedTlsSettings,
        reality_settings: v.tlsMode === 2 ? buildRealityBlock() : preservedRealitySettings,
        utls: {
          ...existingUtls,
          enabled: v.utlsEnabled,
          fingerprint: v.utlsFingerprint,
        },
      });
    }

    case 'trojan': {
      const tls = v.tlsMode === 2 ? 2 : 1;
      return applyFinalmask({
        ...base,
        network: v.network,
        network_settings: buildTransportSettings(),
        tls,
        tls_settings:
          tls === 1
            ? {
                ...existingTlsSettings,
                server_name: v.tlsServerName.trim(),
                allow_insecure: v.tlsAllowInsecure,
                alpn,
                ech: buildEchBlock(existingTlsSettings.ech),
              }
            : preservedTlsSettings,
        reality_settings: tls === 2 ? buildRealityBlock() : preservedRealitySettings,
        utls: {
          ...existingUtls,
          enabled: v.utlsEnabled,
          fingerprint: v.utlsFingerprint,
        },
      });
    }

    case 'hysteria':
      return applyFinalmask({
        ...base,
        version: v.hyVersion,
        bandwidth: {
          ...existingBw,
          up: v.hyUpMbps,
          down: v.hyDownMbps,
        },
        hop_interval: v.hyHopInterval,
        obfs: {
          ...existingObfs,
          open: v.hyObfsOpen,
          type: 'salamander',
          password: v.hyObfsPassword.trim(),
        },
        tls: {
          ...existingTlsObj,
          server_name: v.tlsServerName.trim(),
          allow_insecure: v.tlsAllowInsecure,
          alpn: alpn.length > 0 ? alpn : ['h3'],
          ech: buildEchBlock(existingTlsObj.ech),
        },
      });

    case 'tuic':
      return applyFinalmask({
        ...base,
        version: v.tuicVersion,
        congestion_control: v.tuicCongestion,
        udp_relay_mode: v.tuicUdpRelayMode,
        alpn: alpn.length > 0 ? alpn : ['h3'],
        tls: {
          ...existingTlsObj,
          server_name: v.tlsServerName.trim(),
          allow_insecure: v.tlsAllowInsecure,
        },
      });

    case 'anytls':
      return applyFinalmask({
        ...base,
        tls: {
          ...existingTlsObj,
          server_name: v.tlsServerName.trim(),
          allow_insecure: v.tlsAllowInsecure,
          alpn,
        },
        utls: {
          ...existingUtls,
          enabled: v.utlsEnabled,
          fingerprint: v.utlsFingerprint,
        },
        padding_scheme: v.anytlsPaddingText
          .split('\n')
          .map((l) => l.trim())
          .filter(Boolean),
      });
  }
}

interface NodeFormDrawerProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  editingNode: Schemas['AdminServerDto'] | null;
  allNodes: Schemas['AdminServerDto'][];
  groups: Schemas['ServerGroupDto'][];
  routes: Schemas['ServerRouteDto'][];
  machines: Schemas['ServerMachineDto'][];
}

export function NodeFormDrawer({
  open,
  onOpenChange,
  editingNode,
  allNodes,
  groups,
  routes,
  machines,
}: NodeFormDrawerProps) {
  const toast = useToast();
  const queryClient = useQueryClient();

  const form = useForm<NodeFormValues>({
    resolver: zodResolver(nodeFormSchema),
    defaultValues: buildDefaultValues(editingNode),
  });

  useEffect(() => {
    if (open) {
      form.reset(buildDefaultValues(editingNode));
    }
  }, [editingNode, form, open]);

  const serverType = form.watch('serverType');
  const network = form.watch('network');
  const tlsMode = Number(form.watch('tlsMode'));
  const echEnabled = form.watch('echEnabled');
  const vlessEncryptionEnabled = form.watch('vlessEncryptionEnabled');
  const hyObfsOpen = form.watch('hyObfsOpen');
  const selectedGroups = form.watch('groupIds');
  const selectedRoutes = form.watch('routeIds');

  const echMutation = useMutation({
    mutationFn: async () => {
      const domain =
        form.getValues('echPublicName').trim() ||
        form.getValues('tlsServerName').trim() ||
        'cloudflare-ech.com';
      return unwrapEnvelope(
        await apiClient.GET('/api/v2/{secure_path}/server/manage/generateEchKey', {
          params: {
            path: adminPathParams(),
            query: { public_name: domain },
          },
        }),
      );
    },
    onSuccess: (pair) => {
      form.setValue('echEnabled', true);
      form.setValue('echConfig', pair.config);
      form.setValue('echKey', pair.key);
      toast.success('已生成 ECH X25519 密钥对');
    },
    onError: (err) => {
      toast.error(err instanceof ApiRequestError ? err.message : '生成 ECH 密钥失败');
    },
  });

  const saveMutation = useMutation({
    mutationFn: async (values: NodeFormValues) => {
      const tags = values.tagsText
        .split(',')
        .map((t) => t.trim())
        .filter(Boolean);
      const preserveExisting = editingNode?.type === values.serverType;
      const protocolSettings = serializeProtocolSettings(
        values,
        editingNode?.protocol_settings,
        preserveExisting,
      );
      const customOutbounds = parseOptionalJson(
        values.customOutboundsText,
        '自定义出站 (custom_outbounds)',
        'array',
      );
      const customRoutes = parseOptionalJson(
        values.customRoutesText,
        '自定义路由 (custom_routes)',
        'array',
      );

      return unwrapEnvelope(
        await apiClient.POST('/api/v2/{secure_path}/server/manage/save', {
          params: { path: adminPathParams() },
          body: {
            id: editingNode?.id ?? null,
            type: values.serverType,
            code: values.code.trim() || null,
            parent_id: values.parentId ? Number.parseInt(values.parentId, 10) : null,
            machine_id: values.machineId ? Number.parseInt(values.machineId, 10) : null,
            group_ids: values.groupIds,
            route_ids: values.routeIds,
            name: values.name.trim(),
            rate: values.rate.trim(),
            tags,
            host: values.host.trim(),
            port: values.port.trim(),
            server_port: values.serverPort,
            protocol_settings: protocolSettings,
            custom_outbounds: customOutbounds,
            custom_routes: customRoutes,
            cert_config: editingNode?.cert_config ?? null,
            show: values.show,
            enabled: values.enabled,
          },
        }),
      );
    },
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ['admin', 'nodes'] });
      onOpenChange(false);
      toast.success(editingNode ? '节点配置已保存' : '新节点已创建');
    },
    onError: (err) => {
      toast.error(
        err instanceof ApiRequestError
          ? err.message
          : err instanceof Error
            ? err.message
            : '保存节点失败',
      );
    },
  });

  const handleGenerateReality = () => {
    const kp = generateRealityKeyPair();
    form.setValue('realityPrivateKey', kp.privateKey);
    form.setValue('realityPublicKey', kp.publicKey);
    form.setValue('realityShortId', kp.shortId);
    toast.success('已生成 Reality X25519 密钥对与 ShortID');
  };

  const toggleGroup = (id: number) => {
    const next = selectedGroups.includes(id)
      ? selectedGroups.filter((item) => item !== id)
      : [...selectedGroups, id];
    form.setValue('groupIds', next);
  };

  const toggleRoute = (id: number) => {
    const next = selectedRoutes.includes(id)
      ? selectedRoutes.filter((item) => item !== id)
      : [...selectedRoutes, id];
    form.setValue('routeIds', next);
  };

  const supportsTransport =
    serverType === 'vmess' || serverType === 'vless' || serverType === 'trojan';
  const supportsStandardTls =
    (serverType === 'vmess' && tlsMode === 1) ||
    (serverType === 'vless' && tlsMode === 1) ||
    (serverType === 'trojan' && tlsMode !== 2) ||
    serverType === 'hysteria' ||
    serverType === 'tuic' ||
    serverType === 'anytls';
  const supportsReality =
    (serverType === 'vless' || serverType === 'trojan') && tlsMode === 2;

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DrawerContent className="max-w-3xl">
        <DialogHeader>
          <DialogTitle>{editingNode ? `编辑节点 #${editingNode.id}` : '新建代理节点'}</DialogTitle>
          <DialogDescription>
            切换协议后将自动呈现对应的传输层、TLS / Reality X25519 密钥生成与混淆专属配置。
          </DialogDescription>
        </DialogHeader>

        <form
          onSubmit={form.handleSubmit((vals) => saveMutation.mutate(vals))}
          className="mt-5 space-y-6 pb-6"
        >
          {/* Base Node Fields */}
          <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
            <div className="space-y-1.5">
              <Label>节点协议类型</Label>
              <FormSelect
                control={form.control}
                name="serverType"
                onValueChange={(value) => {
                  const next = value as NodeFormValues['serverType'];
                  if (next === 'trojan' && form.getValues('tlsMode') === 0) {
                    form.setValue('tlsMode', 1);
                  }
                }}
              >
                {SUPPORTED_NODE_PROTOCOLS.map((proto) => (
                  <option key={proto.value} value={proto.value}>
                    {proto.label}
                  </option>
                ))}
              </FormSelect>
            </div>

            <div className="space-y-1.5">
              <Label>节点名称</Label>
              <Input placeholder="香港 IEPL 01" {...form.register('name')} />
            </div>

            <div className="space-y-1.5">
              <Label>客户端连接地址 (Host)</Label>
              <Input placeholder="hk1.example.com" {...form.register('host')} />
            </div>

            <div className="grid grid-cols-2 gap-3">
              <div className="space-y-1.5">
                <Label>连接端口 (支持端口段)</Label>
                <Input
                  placeholder="443 或 20000-30000"
                  className="tabular-nums"
                  {...form.register('port')}
                />
              </div>
              <div className="space-y-1.5">
                <Label>服务端监听端口</Label>
                <Input
                  type="number"
                  className="tabular-nums"
                  {...form.register('serverPort')}
                />
              </div>
            </div>

            <div className="grid grid-cols-2 gap-3">
              <div className="space-y-1.5">
                <Label>流量倍率 (如 1 / 1.5)</Label>
                <Input placeholder="1.0" className="tabular-nums" {...form.register('rate')} />
              </div>
              <div className="space-y-1.5">
                <Label>自定义节点标识码 (选填)</Label>
                <Input placeholder="hk-01" {...form.register('code')} />
              </div>
            </div>

            <div className="space-y-1.5">
              <Label>节点标签 (英文逗号分隔)</Label>
              <Input placeholder="IEPL, 解锁流媒体, 低延迟" {...form.register('tagsText')} />
            </div>

            <div className="space-y-1.5">
              <Label>父节点继承 (选填)</Label>
              <FormSelect control={form.control} name="parentId">
                <option value="">无父节点（独立节点）</option>
                {allNodes
                  .filter((n) => n.id !== editingNode?.id && n.type === serverType)
                  .map((n) => (
                    <option key={n.id} value={String(n.id)}>
                      #{n.id} {n.name}
                    </option>
                  ))}
              </FormSelect>
            </div>

            <div className="space-y-1.5">
              <Label>归属托管机器 (选填)</Label>
              <FormSelect control={form.control} name="machineId">
                <option value="">未绑定机器</option>
                {machines.map((m) => (
                  <option key={m.id} value={String(m.id)}>
                    #{m.id} {m.name}
                  </option>
                ))}
              </FormSelect>
            </div>
          </div>

          {/* Permission Groups & Routes */}
          <div className="grid grid-cols-1 gap-4 border-t border-border pt-4 sm:grid-cols-2">
            <div className="space-y-2">
              <Label>绑定权限组 (决定哪些套餐用户可见)</Label>
              <Glass variant="regular" className="flex flex-wrap gap-1.5 rounded-lg p-2.5 min-h-11">
                {groups.length === 0 ? (
                  <span className="text-xs text-muted">请先在权限组管理中创建分组</span>
                ) : (
                  groups.map((g) => {
                    const active = selectedGroups.includes(g.id);
                    return (
                      <label
                        key={g.id}
                        className={`flex items-center gap-2 rounded-md px-2.5 py-1 text-xs font-medium transition-colors duration-150 cursor-pointer ${
                          active ? 'bg-brand-soft text-brand' : 'text-secondary hover:text-foreground'
                        }`}
                      >
                        <Checkbox
                          name="groupIds"
                          value={String(g.id)}
                          checked={active}
                          onCheckedChange={() => toggleGroup(g.id)}
                        />
                        <span>{g.name}</span>
                      </label>
                    );
                  })
                )}
              </Glass>
            </div>

            <div className="space-y-2">
              <Label>绑定路由审计规则 (选填)</Label>
              <Glass variant="regular" className="flex flex-wrap gap-1.5 rounded-lg p-2.5 min-h-11">
                {routes.length === 0 ? (
                  <span className="text-xs text-muted">暂无路由规则</span>
                ) : (
                  routes.map((r) => {
                    const active = selectedRoutes.includes(r.id);
                    return (
                      <label
                        key={r.id}
                        className={`flex items-center gap-2 rounded-md px-2.5 py-1 text-xs font-medium transition-colors duration-150 cursor-pointer ${
                          active ? 'bg-brand-soft text-brand' : 'text-secondary hover:text-foreground'
                        }`}
                      >
                        <Checkbox
                          name="routeIds"
                          value={String(r.id)}
                          checked={active}
                          onCheckedChange={() => toggleRoute(r.id)}
                        />
                        <span>{r.remarks}</span>
                      </label>
                    );
                  })
                )}
              </Glass>
            </div>
          </div>

          {/* Dynamic Protocol Settings Section */}
          <div className="space-y-4 border-t border-border pt-4">
            <h3 className="text-sm font-semibold text-foreground">
              {serverType.toUpperCase()} 协议专属参数
            </h3>

            {/* 1. Shadowsocks */}
            {serverType === 'shadowsocks' && (
              <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                <div className="space-y-1.5">
                  <Label>加密算法 (Cipher，含 SS2022)</Label>
                  <FormSelect control={form.control} name="ssCipher">
                    <option value="2022-blake3-aes-128-gcm">2022-blake3-aes-128-gcm</option>
                    <option value="2022-blake3-aes-256-gcm">2022-blake3-aes-256-gcm</option>
                    <option value="2022-blake3-chacha20-poly1305">
                      2022-blake3-chacha20-poly1305
                    </option>
                    <option value="aes-128-gcm">aes-128-gcm</option>
                    <option value="aes-256-gcm">aes-256-gcm</option>
                    <option value="chacha20-ietf-poly1305">chacha20-ietf-poly1305</option>
                  </FormSelect>
                </div>

                <div className="space-y-1.5">
                  <Label>混淆插件 (Plugin)</Label>
                  <FormSelect control={form.control} name="ssPlugin">
                    <option value="">不启用插件</option>
                    <option value="obfs">simple-obfs</option>
                    <option value="v2ray-plugin">v2ray-plugin</option>
                    <option value="shadow-tls">shadow-tls</option>
                    <option value="restls">restls</option>
                  </FormSelect>
                </div>

                {form.watch('ssPlugin') && (
                  <div className="space-y-1.5 sm:col-span-2">
                    <Label>插件参数 (plugin_opts)</Label>
                    <Input
                      placeholder="obfs=http;obfs-host=www.bing.com"
                      className="font-mono"
                      {...form.register('ssPluginOpts')}
                    />
                  </div>
                )}
              </div>
            )}

            {/* 2. VLESS Flow & Post-Quantum VLESS Encryption (Xray v26 vlessenc) */}
            {serverType === 'vless' && (
              <div className="space-y-4">
                <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                  <div className="space-y-1.5">
                    <Label>流控算法 (Flow)</Label>
                    <FormSelect control={form.control} name="vlessFlow">
                      <option value="">无流控 (XHTTP / WS / gRPC 推荐)</option>
                      <option value="xtls-rprx-vision">xtls-rprx-vision (TCP + Reality/TLS)</option>
                      <option value="xtls-rprx-vision-udp443">
                        xtls-rprx-vision-udp443 (仅客户端放行 UDP 443，服务端自动规范为 vision)
                      </option>
                    </FormSelect>
                  </div>

                  <div className="flex items-end pb-1">
                    <label className="inline-flex items-center gap-2 text-xs font-medium text-foreground cursor-pointer">
                      <Switch
                        checked={vlessEncryptionEnabled}
                        onCheckedChange={(v) => form.setValue('vlessEncryptionEnabled', v)}
                      />
                      <span>启用 VLESS 抗量子加密 (Xray v26 vlessenc)</span>
                    </label>
                  </div>
                </div>

                {vlessEncryptionEnabled && (
                  <Glass variant="regular" className="space-y-3 rounded-xl p-4">
                    <p className="text-xs text-secondary">
                      使用 <code className="font-mono">xray vlessenc</code> 生成服务端解密串与客户端加密串；服务端串通过 UniProxy <code className="font-mono">decryption</code> 下发给节点，客户端串自动编码至订阅。
                    </p>
                    <div className="space-y-1.5">
                      <Label>客户端加密参数 (encryption)</Label>
                      <Input
                        className="font-mono text-xs"
                        placeholder="mlkem768x25519plus.native.0rtt...."
                        {...form.register('vlessEncryption')}
                      />
                    </div>
                    <div className="space-y-1.5">
                      <Label>服务端解密参数 (decryption)</Label>
                      <Input
                        className="font-mono text-xs"
                        placeholder="mlkem768x25519plus.native.600s...."
                        {...form.register('vlessDecryption')}
                      />
                    </div>
                  </Glass>
                )}
              </div>
            )}

            {/* 3. Transport Layer (VMess / VLESS / Trojan) */}
            {supportsTransport && (
              <div className="space-y-3">
                <div className="grid grid-cols-1 gap-4 sm:grid-cols-3">
                  <div className="space-y-1.5">
                    <Label>传输层协议 (Network)</Label>
                    <FormSelect control={form.control} name="network">
                      <option value="tcp">TCP</option>
                      <option value="ws">WebSocket (WS)</option>
                      <option value="grpc">gRPC</option>
                      <option value="h2">HTTP/2</option>
                      <option value="httpupgrade">HTTPUpgrade</option>
                      {(serverType === 'vless' || serverType === 'trojan') && (
                        <option value="xhttp">XHTTP (SplitHTTP / Xray v26)</option>
                      )}
                    </FormSelect>
                  </div>

                  {(network === 'ws' ||
                    network === 'h2' ||
                    network === 'httpupgrade' ||
                    network === 'xhttp') && (
                    <>
                      <div className="space-y-1.5">
                        <Label>传输路径 (Path)</Label>
                        <Input placeholder="/ws" className="font-mono" {...form.register('wsPath')} />
                      </div>
                      <div className="space-y-1.5">
                        <Label>伪装域名 (Host Header)</Label>
                        <Input
                          placeholder="cdn.example.com"
                          className="font-mono"
                          {...form.register('wsHost')}
                        />
                      </div>
                    </>
                  )}

                  {network === 'grpc' && (
                    <div className="space-y-1.5 sm:col-span-2">
                      <Label>gRPC ServiceName</Label>
                      <Input
                        placeholder="grpc"
                        className="font-mono"
                        {...form.register('grpcServiceName')}
                      />
                    </div>
                  )}
                </div>

                {network === 'xhttp' && (
                  <Glass variant="regular" className="grid grid-cols-1 gap-3 rounded-xl p-4 sm:grid-cols-3">
                    <div className="space-y-1.5">
                      <Label>XHTTP 模式 (mode)</Label>
                      <FormSelect control={form.control} name="xhttpMode">
                        <option value="auto">auto (自动协商)</option>
                        <option value="packet-up">packet-up (CDN 友好)</option>
                        <option value="stream-up">stream-up (流式上行)</option>
                        <option value="stream-one">stream-one (单连接全双工)</option>
                      </FormSelect>
                    </div>
                    <div className="space-y-1.5 sm:col-span-2">
                      <Label>XHTTP 扩展参数 extra (选填 JSON 对象)</Label>
                      <Textarea
                        rows={3}
                        className="font-mono text-xs"
                        placeholder='{"noGRPCHeader":true,"xPaddingBytes":"100-1000","scMaxEachPostBytes":1000000}'
                        {...form.register('xhttpExtraText')}
                      />
                      <p className="text-[11px] text-secondary">
                        必须为 JSON 对象（不可填数组）。注意：sing-box 官方不支持 XHTTP，会跳过此类节点，若需兼容 sing-box 请同时保留 TCP/WS/gRPC 节点。
                      </p>
                    </div>
                  </Glass>
                )}
              </div>
            )}

            {/* 4. Security Mode Selector for VMess / VLESS / Trojan */}
            {supportsTransport && (
              <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
                <div className="space-y-1.5">
                  <Label>传输层加密模式</Label>
                  <FormSelect control={form.control} name="tlsMode">
                    {serverType !== 'trojan' && <option value={0}>不启用 TLS</option>}
                    <option value={1}>标准 TLS</option>
                    {(serverType === 'vless' || serverType === 'trojan') && (
                      <option value={2}>Reality (X25519 免证书抗审查)</option>
                    )}
                  </FormSelect>
                </div>

                <div className="space-y-1.5">
                  <Label>uTLS 客户端指纹伪装</Label>
                  <FormSelect control={form.control} name="utlsFingerprint">
                    <option value="chrome">Chrome (Xray v26.11.9 含 Chrome 155+)</option>
                    <option value="firefox">Firefox</option>
                    <option value="safari">Safari</option>
                    <option value="ios">iOS</option>
                    <option value="android">Android</option>
                    <option value="edge">Edge</option>
                    <option value="360">360</option>
                    <option value="qq">QQ</option>
                    <option value="random">Random</option>
                    <option value="randomized">Randomized</option>
                  </FormSelect>
                </div>
              </div>
            )}

            {/* 5. Reality Keypair Generator & Settings */}
            {supportsReality && (
              <div className="space-y-4 rounded-xl border border-brand/30 bg-brand-soft/35 p-4">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div>
                    <h4 className="text-xs font-semibold text-foreground">
                      Reality X25519 握手与密钥配置
                    </h4>
                    <p className="text-xs text-secondary">
                      服务端私钥下发至节点后端，公钥与 ShortID 自动编码至客户端订阅。
                    </p>
                  </div>
                  <Button
                    type="button"
                    size="sm"
                    onClick={handleGenerateReality}
                  >
                    <KeyRound className="h-3.5 w-3.5" />
                    <span>生成 Reality 密钥对</span>
                  </Button>
                </div>

                <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                  <div className="space-y-1.5">
                    <Label>目标偷取域名 (Dest SNI)</Label>
                    <Input
                      placeholder="www.microsoft.com"
                      {...form.register('realityServerName')}
                    />
                  </div>
                  <div className="space-y-1.5">
                    <Label>目标握手端口</Label>
                    <Input
                      type="number"
                      className="tabular-nums"
                      {...form.register('realityServerPort')}
                    />
                  </div>
                  <div className="space-y-1.5 sm:col-span-2">
                    <Label>服务端私钥 (Private Key)</Label>
                    <Input
                      className="font-mono text-xs"
                      placeholder="点击上方按钮自动生成 X25519 私钥"
                      {...form.register('realityPrivateKey')}
                    />
                  </div>
                  <div className="space-y-1.5">
                    <Label>客户端公钥 (Public Key)</Label>
                    <Input
                      className="font-mono text-xs"
                      placeholder="自动派生公钥"
                      {...form.register('realityPublicKey')}
                    />
                  </div>
                  <div className="space-y-1.5">
                    <Label>Short ID (Hex)</Label>
                    <Input
                      className="font-mono text-xs"
                      placeholder="8-16 位十六进制"
                      {...form.register('realityShortId')}
                    />
                  </div>
                  <div className="space-y-1.5">
                    <Label>SpiderX 路径 (选填)</Label>
                    <Input
                      className="font-mono text-xs"
                      placeholder="/"
                      {...form.register('realitySpiderX')}
                    />
                  </div>
                  <div className="space-y-1.5 sm:col-span-2">
                    <Label>ML-DSA-65 服务端签名种子 mldsa65Seed (Xray v26 选填)</Label>
                    <Input
                      className="font-mono text-xs"
                      placeholder="使用 xray mldsa65 生成，仅下发至节点后端"
                      {...form.register('realityMldsa65Seed')}
                    />
                  </div>
                  <div className="space-y-1.5 sm:col-span-2">
                    <Label>ML-DSA-65 客户端验证公钥 mldsa65Verify / pqv (选填)</Label>
                    <Input
                      className="font-mono text-xs"
                      placeholder="仅 Xray v26+ / Shadowrocket 支持 pqv，Mihomo / Stash / Loon / sing-box 暂不支持"
                      {...form.register('realityMldsa65Verify')}
                    />
                    <p className="text-[11px] text-secondary">
                      启用 mldsa65Seed 需要节点端支持读取并传入 Xray-core v26.11.9+（官方未打补丁的 Xboard-Node v1.13 不会消费该字段），且启用后未支持 pqv 的客户端将无法握手。
                    </p>
                  </div>
                  <div className="sm:col-span-2 pt-1">
                    <label className="inline-flex items-center gap-2 text-xs font-medium text-foreground cursor-pointer">
                      <Switch
                        checked={form.watch('realitySupportX25519Mlkem768')}
                        onCheckedChange={(v) => form.setValue('realitySupportX25519Mlkem768', v)}
                      />
                      <span>
                        Mihomo / Stash 启用 X25519MLKEM768 混合密钥交换 (support-x25519mlkem768，独立于 ML-DSA-65)
                      </span>
                    </label>
                  </div>
                </div>
              </div>
            )}

            {/* 6. Hysteria2 Bandwidth & Salamander Obfs */}
            {serverType === 'hysteria' && (
              <Glass variant="regular" className="space-y-4 rounded-xl p-4">
                <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
                  <div className="space-y-1.5">
                    <Label>协议版本</Label>
                    <FormSelect control={form.control} name="hyVersion">
                      <option value={2}>Hysteria 2</option>
                      <option value={1}>Hysteria 1</option>
                    </FormSelect>
                  </div>
                  <div className="space-y-1.5">
                    <Label>上行带宽 (Mbps)</Label>
                    <Input type="number" {...form.register('hyUpMbps')} />
                  </div>
                  <div className="space-y-1.5">
                    <Label>下行带宽 (Mbps)</Label>
                    <Input type="number" {...form.register('hyDownMbps')} />
                  </div>
                  <div className="space-y-1.5">
                    <Label>端口跳跃间隔 (秒)</Label>
                    <Input type="number" {...form.register('hyHopInterval')} />
                  </div>
                </div>

                <div className="flex items-center justify-between border-t border-border pt-3">
                  <span className="text-xs font-medium text-foreground">
                    启用 Salamander QUIC 流量混淆
                  </span>
                  <Switch
                    checked={hyObfsOpen}
                    onCheckedChange={(v) => form.setValue('hyObfsOpen', v)}
                  />
                </div>

                {hyObfsOpen && (
                  <div className="flex items-end gap-2">
                    <div className="flex-1 space-y-1.5">
                      <Label>Salamander 混淆密码</Label>
                      <Input
                        className="font-mono"
                        {...form.register('hyObfsPassword')}
                      />
                    </div>
                    <Button
                      type="button"
                      variant="outline"
                      onClick={() => form.setValue('hyObfsPassword', generateRandomHex(12))}
                    >
                      随机生成
                    </Button>
                  </div>
                )}
              </Glass>
            )}

            {/* 7. TUIC Specific */}
            {serverType === 'tuic' && (
              <div className="grid grid-cols-1 gap-4 sm:grid-cols-3">
                <div className="space-y-1.5">
                  <Label>TUIC 版本</Label>
                  <FormSelect control={form.control} name="tuicVersion">
                    <option value={5}>TUIC v5</option>
                    <option value={4}>TUIC v4</option>
                  </FormSelect>
                </div>
                <div className="space-y-1.5">
                  <Label>拥塞控制算法</Label>
                  <FormSelect control={form.control} name="tuicCongestion">
                    <option value="bbr">BBR</option>
                    <option value="cubic">Cubic</option>
                    <option value="new_reno">New Reno</option>
                  </FormSelect>
                </div>
                <div className="space-y-1.5">
                  <Label>UDP 中继模式</Label>
                  <FormSelect control={form.control} name="tuicUdpRelayMode">
                    <option value="native">Native</option>
                    <option value="quic">QUIC</option>
                  </FormSelect>
                </div>
              </div>
            )}

            {/* 8. AnyTLS Padding Scheme */}
            {serverType === 'anytls' && (
              <div className="space-y-1.5">
                <div className="flex items-center justify-between">
                  <Label>AnyTLS 长度填充策略 (padding_scheme，每行一条)</Label>
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    onClick={() => form.setValue('anytlsPaddingText', DEFAULT_ANYTLS_PADDING)}
                  >
                    恢复官方默认策略
                  </Button>
                </div>
                <Textarea
                  rows={5}
                  className="font-mono text-xs"
                  {...form.register('anytlsPaddingText')}
                />
              </div>
            )}

            {/* 9. Standard TLS + Optional ECH Generator */}
            {supportsStandardTls && (
              <Glass variant="regular" className="space-y-4 rounded-xl p-4">
                <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                  <div className="space-y-1.5">
                    <Label>TLS SNI (server_name)</Label>
                    <Input placeholder="node.example.com" {...form.register('tlsServerName')} />
                  </div>
                  <div className="space-y-1.5">
                    <Label>ALPN 协商列表 (逗号分隔)</Label>
                    <Input placeholder="h2,http/1.1" {...form.register('tlsAlpnText')} />
                  </div>
                </div>

                <div className="flex flex-wrap items-center justify-between gap-4">
                  <label className="inline-flex items-center gap-2 text-xs text-foreground cursor-pointer">
                    <Switch
                      checked={form.watch('tlsAllowInsecure')}
                      onCheckedChange={(v) => form.setValue('tlsAllowInsecure', v)}
                    />
                    <span>跳过客户端证书校验 (allow_insecure)</span>
                  </label>

                  {serverType !== 'tuic' && serverType !== 'anytls' && (
                    <div className="flex items-center gap-2">
                      <Switch
                        checked={echEnabled}
                        onCheckedChange={(v) => form.setValue('echEnabled', v)}
                      />
                      <span className="text-xs font-medium">启用 ECH 加密客户端问候</span>
                      <Button
                        type="button"
                        variant="outline"
                        size="sm"
                        disabled={echMutation.isPending}
                        onClick={() => echMutation.mutate()}
                      >
                        <Sparkles className="h-3.5 w-3.5 text-brand" />
                        <span>生成 ECH 密钥</span>
                      </Button>
                    </div>
                  )}
                </div>

                {echEnabled && (
                  <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 pt-1">
                    <div className="space-y-1.5">
                      <Label>ECH Configs (PEM)</Label>
                      <Textarea
                        rows={4}
                        className="font-mono text-xs"
                        {...form.register('echConfig')}
                      />
                    </div>
                    <div className="space-y-1.5">
                      <Label>ECH Private Key (PEM)</Label>
                      <Textarea
                        rows={4}
                        className="font-mono text-xs"
                        {...form.register('echKey')}
                      />
                    </div>
                  </div>
                )}
              </Glass>
            )}

            {/* 10. Xray v26 Finalmask & Custom Outbounds / Routes (JSON) */}
            <Glass variant="regular" className="space-y-4 rounded-xl p-4">
              <div>
                <h4 className="text-xs font-semibold text-foreground">
                  Xray v26 高级遮蔽与自定义出站/路由 (选填 JSON)
                </h4>
                <p className="text-xs text-secondary">
                  支持透传 Xray v26.11.9 <code className="font-mono">finalmask</code>、自定义出站（如放行特殊内网目标）与路由规则；留空则不下发，编辑保存时自动保留其他未知扩展字段。
                </p>
              </div>
              <div className="space-y-1.5">
                <Label>Finalmask 流量遮蔽配置 (finalmask JSON 对象)</Label>
                <Textarea
                  rows={3}
                  className="font-mono text-xs"
                  placeholder='{"tcp":[{"type":"fragment","settings":{"packets":"tlshello","length":"10-20","interval":"10-20"}}]}'
                  {...form.register('finalmaskText')}
                />
                <p className="text-[11px] text-secondary">
                  必须为 JSON 对象（不可填数组）。需要节点后端实际消费 UniProxy 顶层 <code className="font-mono">finalmask</code> 并运行 Xray-core v26.11.9+（未打补丁的 Xboard-Node v1.13 会忽略此字段）。
                </p>
              </div>
              <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                <div className="space-y-1.5">
                  <Label>自定义出站 (custom_outbounds JSON 数组)</Label>
                  <Textarea
                    rows={3}
                    className="font-mono text-xs"
                    placeholder='[{"tag":"direct","protocol":"freedom"}]'
                    {...form.register('customOutboundsText')}
                  />
                </div>
                <div className="space-y-1.5">
                  <Label>自定义路由 (custom_routes JSON 数组)</Label>
                  <Textarea
                    rows={3}
                    className="font-mono text-xs"
                    placeholder='[{"type":"field","domain":["geosite:cn"],"outboundTag":"direct"}]'
                    {...form.register('customRoutesText')}
                  />
                </div>
              </div>
            </Glass>
          </div>

          {/* Footer Switches & Submit */}
          <div className="flex flex-wrap items-center justify-between gap-4 border-t border-border pt-4">
            <div className="flex items-center gap-6">
              <label className="inline-flex items-center gap-2 text-xs font-medium text-foreground cursor-pointer">
                <Switch
                  checked={form.watch('show')}
                  onCheckedChange={(v) => form.setValue('show', v)}
                />
                <span>向订阅用户展示</span>
              </label>

              <label className="inline-flex items-center gap-2 text-xs font-medium text-foreground cursor-pointer">
                <Switch
                  checked={form.watch('enabled')}
                  onCheckedChange={(v) => form.setValue('enabled', v)}
                />
                <span>允许节点后端同步</span>
              </label>
            </div>

            <div className="flex items-center gap-2">
              <Button type="button" variant="outline" onClick={() => onOpenChange(false)}>
                取消
              </Button>
              <Button type="submit" disabled={saveMutation.isPending}>
                {saveMutation.isPending ? '保存中...' : '保存节点配置'}
              </Button>
            </div>
          </div>
        </form>
      </DrawerContent>
    </Dialog>
  );
}
