import { defineConfig } from '@playwright/test'
import { existsSync } from 'node:fs'
const installedChrome =
  process.platform === 'win32' && existsSync('C:/Program Files/Google/Chrome/Application/chrome.exe')
const baseURL = 'http://127.0.0.1:1427'
export default defineConfig({
  testDir: './e2e',
  workers: 1,
  timeout: 65000,
  expect: { timeout: 10000 },
  outputDir: process.env.DY_TEST_RESULTS || 'test-results',
  use: {
    baseURL,
    viewport: { width: 1536, height: 1024 },
    locale: 'zh-CN',
    headless: true,
    launchOptions: {
      ...(installedChrome
        ? { executablePath: 'C:/Program Files/Google/Chrome/Application/chrome.exe' }
        : {}),
      args: ['--disable-background-networking', '--disable-component-update'],
    },
  },
  webServer: {
    command: 'npm run preview -- --host 127.0.0.1 --port 1427 --strictPort',
    url: baseURL,
    reuseExistingServer: false,
    timeout: 60000,
  },
})
