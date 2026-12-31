import macos from '../../tools/bench/benchmark.json';
import android from '../../tools/bench/benchmark-android.json';
import { repository } from './release';

const reportBase = `${repository}/blob/main/docs`;
const names: Record<string, string> = {
  giligili: 'GiliGili',
  bilibili: '哔哩哔哩官方',
  piliplus: 'PiliPlus',
  chrome: 'Chrome 网页端',
};

function median(values: number[]) {
  const sorted = values.toSorted((a, b) => a - b);
  const middle = Math.floor(sorted.length / 2);
  return sorted.length % 2 ? sorted[middle] : (sorted[middle - 1] + sorted[middle]) / 2;
}

function mean(values: number[]) {
  return values.reduce((sum, n) => sum + n, 0) / values.length;
}

function summarize(report: typeof macos | typeof android, homeMemory: typeof mean) {
  return report.clients.map(client => ({
    id: client.name,
    primary: client.name === 'giligili',
    name: names[client.name],
    version: client.version,
    startup: median(client.cold_s),
    idle: homeMemory(client.home.map(sample => sample.memory_mb)),
    playback: median(client.four_k.map(sample => sample.memory_mb)),
    playbackCpu: median(client.four_k.map(sample => sample.cpu)),
    hdMemory: median(client.daily.map(sample => sample.memory_mb)),
    hdCpu: median(client.daily.map(sample => sample.cpu)),
    installer: client.package_mb,
  })).sort((a, b) => Number(b.primary) - Number(a.primary));
}

const macClients = summarize(macos, mean);
const official = macClients.find(client => client.id === 'bilibili')!;
export const macMemoryShare = Math.round(macClients[0].playback / official.playback * 100);

export const benchmarks = [
  {
    id: 'macos',
    label: 'macOS',
    device: macos.environment,
    codec: macos.codec,
    memory: '进程树物理内存',
    report: `${reportBase}/BENCHMARK.md`,
    clients: macClients,
    ...measurements(true),
  },
  {
    id: 'android',
    label: 'Android',
    device: '一加 Ace 3 · 16 GB · Android 17',
    codec: android.codec,
    memory: '应用总 PSS',
    report: `${reportBase}/android/BENCHMARK.md`,
    clients: summarize(android, median),
    ...measurements(false),
  },
];

function measurements(fullscreen: boolean) {
  const hd = fullscreen ? '1080p 窗口播放' : '1080p 在线播放';
  const uhd = fullscreen ? '4K 全屏播放' : '4K 在线播放';
  const metrics = [
    { key: 'startup', label: '冷启动', unit: 's', digits: 2 },
    { key: 'idle', label: '首页内存', unit: 'MB', digits: 0 },
    { key: 'playback', label: fullscreen ? '4K 全屏内存' : '4K 播放内存', unit: 'MB', digits: 0 },
    { key: 'installer', label: '安装包大小', unit: 'MB', digits: 1 },
  ] as const;

  const charts = metrics.filter(m => m.key === 'playback' || m.key === 'startup').reverse();

  const rows = [
    { key: 'hdMemory', label: `${hd}内存`, unit: 'MB', digits: 2 },
    { key: 'playback', label: `${uhd}内存`, unit: 'MB', digits: 2 },
    { key: 'hdCpu', label: `${hd} CPU`, unit: '%', digits: 2 },
    { key: 'playbackCpu', label: `${uhd} CPU`, unit: '%', digits: 2 },
    { key: 'idle', label: '首页静置内存', unit: 'MB', digits: 2 },
    { key: 'startup', label: '冷启动耗时', unit: 's', digits: 3 },
    { key: 'installer', label: '安装包大小', unit: 'MB', digits: 2 },
  ] as const;
  return { metrics, charts, rows };
}
