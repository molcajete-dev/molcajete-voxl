export type Locale = 'en' | 'ko';

const MESSAGES = {
  en: {
    connecting: 'Connecting…',
    reconnecting: 'Reconnecting…',
    disconnected: 'Session disconnected',
    connectionFailed: 'Connection failed',
    insecureContext:
      'voxl needs HTTPS or localhost: browsers only decode video on secure pages.',
    missingWebCodecs: 'This browser lacks WebCodecs/OffscreenCanvas support.',
    openMenuTitle: 'Session menu (Ctrl+Alt+Shift)',
    filesTitle: 'Files',
    filesHeader: 'Files',
    upload: 'Upload',
    uploadFolderTitle: 'Upload a folder to this folder',
    refreshTitle: 'Refresh',
    closeTitle: 'Close',
    dropToUpload: 'Drop to upload',
    dropIntoApp: 'Drop into app',
    folderErrorTitle: 'Can’t open this folder',
    folderErrorDetail: 'The computer did not respond. Try again in a moment.',
    noFilesTitle: 'No files yet',
    noFilesUpload: 'Drop files anywhere on the screen, or use Upload, to add them here.',
    noFilesReadOnly: 'Files in this folder will show up here.',
    fullscreenTitle: 'Fullscreen (captures browser shortcuts)',
    keyboardTitle: 'Keyboard',
    trackpadTitle: 'Trackpad mode',
    micOnTitle: 'Turn microphone on',
    micOffTitle: 'Turn microphone off',
    micBlocked: 'Microphone access was blocked',
    micUnavailable: 'No microphone available',
    displayPickerTitle: 'Switch display for all viewers',
  },
  ko: {
    connecting: '연결 중…',
    reconnecting: '다시 연결 중…',
    disconnected: '세션 연결이 종료되었습니다',
    connectionFailed: '연결에 실패했습니다',
    insecureContext:
      'voxl은 HTTPS 또는 localhost 환경에서만 비디오 디코딩(WebCodecs)을 지원합니다.',
    missingWebCodecs: '이 브라우저는 WebCodecs 또는 OffscreenCanvas를 지원하지 않습니다.',
    openMenuTitle: '세션 메뉴 (Ctrl+Alt+Shift)',
    filesTitle: '파일',
    filesHeader: '파일',
    upload: '업로드',
    uploadFolderTitle: '현재 폴더로 폴더 업로드',
    refreshTitle: '새로고침',
    closeTitle: '닫기',
    dropToUpload: '놓아서 업로드',
    dropIntoApp: '앱으로 파일 드롭',
    folderErrorTitle: '폴더를 열 수 없습니다',
    folderErrorDetail: '호스트가 응답하지 않습니다. 잠시 후 다시 시도하세요.',
    noFilesTitle: '파일이 없습니다',
    noFilesUpload: '화면에 파일을 끌어다 놓거나 업로드를 눌러 추가하세요.',
    noFilesReadOnly: '이 폴더의 파일이 여기에 표시됩니다.',
    fullscreenTitle: '전체 화면 (브라우저 단축키 캡처)',
    keyboardTitle: '가상 키보드',
    trackpadTitle: '트랙패드 모드',
    micOnTitle: '마이크 켜기',
    micOffTitle: '마이크 끄기',
    micBlocked: '마이크 권한이 차단되었습니다',
    micUnavailable: '사용 가능한 마이크가 없습니다',
    displayPickerTitle: '모든 뷰어의 디스플레이 전환',
  },
} as const;

export type MessageKey = keyof typeof MESSAGES.en;

let currentLocale: Locale =
  typeof navigator !== 'undefined' && navigator.language.toLowerCase().startsWith('ko')
    ? 'ko'
    : 'en';

export function setLocale(locale?: string) {
  if (!locale) return;
  currentLocale = locale.toLowerCase().startsWith('ko') ? 'ko' : 'en';
}

export function getLocale(): Locale {
  return currentLocale;
}

export function t(key: MessageKey): string {
  return MESSAGES[currentLocale][key];
}
