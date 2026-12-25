import { describe, expect, it } from "vitest";
import {
  diskFor,
  type DiskInfo,
  formatBytes,
  formatDisk,
  formatFolderSize,
  formatResourceUsage,
  formatSize,
  type ResourceUsage,
} from "../../lib/resourceUsage";

const GIB = 1024 ** 3;
const MIB = 1024 ** 2;

const usage = (over: Partial<ResourceUsage> = {}): ResourceUsage => ({
  cpuPercent: 12.4,
  memUsedBytes: 5.2 * GIB,
  memTotalBytes: 16 * GIB,
  tyllerBytes: 340 * MIB,
  load1: 0.823,
  cpuCount: 8,
  hostName: "devbox",
  disks: [],
  ...over,
});

const disk = (mountPoint: string, used: number, total: number): DiskInfo => ({
  mountPoint,
  name: mountPoint,
  usedBytes: used,
  totalBytes: total,
  removable: false,
});

describe("formatBytes", () => {
  it("uses M below a gigabyte and G above", () => {
    expect(formatBytes(340 * MIB)).toBe("340M");
    expect(formatBytes(5.25 * GIB)).toBe("5.3G");
    expect(formatBytes(15.6 * GIB)).toBe("16G");
    expect(formatBytes(0)).toBe("0M");
  });

  it("spells the unit out for the card", () => {
    expect(formatSize(340 * MIB)).toBe("340 MB");
    expect(formatSize(5.25 * GIB)).toBe("5.3 GB");
  });

  it("switches to T for disks of a terabyte and more", () => {
    expect(formatBytes(1000 * GIB)).toBe("1.0T");
    expect(formatBytes(1.86 * 1024 * GIB)).toBe("1.9T");
    expect(formatBytes(12 * 1024 * GIB)).toBe("12T");
    expect(formatSize(2 * 1024 * GIB)).toBe("2.0 TB");
  });
});

describe("diskFor", () => {
  const disks = [disk("/", 1, 2), disk("/home", 1, 2), disk("/home/ada/data", 1, 2)];

  it("picks the disk with the longest mount point holding the path", () => {
    expect(diskFor("/home/ada/code", disks)?.mountPoint).toBe("/home");
    expect(diskFor("/home/ada/data/x", disks)?.mountPoint).toBe("/home/ada/data");
    expect(diskFor("/home/ada/data", disks)?.mountPoint).toBe("/home/ada/data");
    expect(diskFor("/etc", disks)?.mountPoint).toBe("/");
  });

  it("matches whole folder names, not prefixes", () => {
    expect(diskFor("/homework", disks)?.mountPoint).toBe("/");
  });

  it("reads Windows drives without regard to case or slash direction", () => {
    const win = [disk("C:\\", 1, 2), disk("D:\\", 1, 2)];
    expect(diskFor("d:/Projects/x", win)?.mountPoint).toBe("D:\\");
    expect(diskFor("C:\\Users\\me", win)?.mountPoint).toBe("C:\\");
    expect(diskFor("E:\\x", win)).toBeNull();
  });

  it("has nothing for no path", () => {
    expect(diskFor(null, disks)).toBeNull();
  });
});

describe("formatDisk", () => {
  it("labels used of total and grades how full it is", () => {
    const shown = formatDisk(disk("/home", 120 * GIB, 800 * GIB));
    expect(shown).toMatchObject({
      label: "Disk 120/800G",
      percent: 15,
      level: "calm",
      used: "120 GB",
      total: "800 GB",
    });
    expect(formatDisk(disk("/", 75 * GIB, 100 * GIB)).level).toBe("warm");
    expect(formatDisk(disk("/", 95 * GIB, 100 * GIB)).level).toBe("busy");
    expect(formatDisk(disk("/", 0, 0)).percent).toBe(0);
  });

  it("keeps each figure's own unit when they differ", () => {
    expect(formatDisk(disk("/", 500 * MIB, 1.8 * 1024 * GIB)).label).toBe(
      "Disk 500M/1.8T",
    );
  });
});

describe("formatFolderSize", () => {
  it("says how big a folder is and how much is in it", () => {
    expect(
      formatFolderSize({ bytes: 5.25 * GIB, files: 1200, folders: 30, complete: true, unreadable: 0 }),
    ).toEqual({ size: "5.3 GB", detail: "1,200 files in 30 folders" });
  });

  it("marks a lower bound and what it could not read", () => {
    expect(
      formatFolderSize({ bytes: 340 * MIB, files: 1, folders: 1, complete: false, unreadable: 2 }),
    ).toEqual({ size: "≥ 340 MB", detail: "1 file in 1 folder, still counting when it stopped, 2 unreadable" });
  });
});

describe("formatResourceUsage", () => {
  it("gives the status bar labels and the card's figures", () => {
    const shown = formatResourceUsage(usage());
    expect(shown.host).toBe("devbox");
    expect(shown.cpu).toEqual({
      label: "CPU 12%",
      percent: 12,
      level: "calm",
      cores: "8 cores",
    });
    expect(shown.memory).toEqual({
      label: "RAM 5.2/16G",
      percent: 33,
      level: "calm",
      used: "5.2 GB",
      total: "16 GB",
    });
    expect(shown.tyller).toBe("340 MB");
    expect(shown.load).toBe("0.82");
  });

  it("grades load as calm, warm and busy", () => {
    expect(formatResourceUsage(usage({ cpuPercent: 72 })).cpu.level).toBe("warm");
    expect(formatResourceUsage(usage({ cpuPercent: 91 })).cpu.level).toBe("busy");
    expect(
      formatResourceUsage(usage({ memUsedBytes: 15 * GIB })).memory.level,
    ).toBe("busy");
  });

  it("leaves out the load average and host name where the host has none", () => {
    const shown = formatResourceUsage(usage({ load1: null, hostName: " " }));
    expect(shown.load).toBeNull();
    expect(shown.host).toBeNull();
  });

  it("never divides by zero or overflows a bar", () => {
    const empty = formatResourceUsage(
      usage({ memUsedBytes: 0, memTotalBytes: 0, cpuPercent: 100.4 }),
    );
    expect(empty.memory.percent).toBe(0);
    expect(empty.memory.level).toBe("calm");
    expect(empty.cpu.percent).toBe(100);
  });
});
