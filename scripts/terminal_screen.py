"""Small VT screen reader for asserting Ratatui output after incremental redraws.

Tests must inspect the rendered screen: words can be split across cursor moves
and can reuse characters from a prior frame. No third-party terminal is needed.
"""
import codecs
import re


class Screen:
    def __init__(self, width=80, height=24):
        self.width, self.height = width, height
        self.decoder = codecs.getincrementaldecoder('utf-8')('replace')
        self.pending = ''
        self.saved = (0, 0)
        self.clear()

    def clear(self):
        self.rows = [[' '] * self.width for _ in range(self.height)]
        self.x = self.y = 0

    def feed(self, data):
        self.pending += self.decoder.decode(data)
        i = 0
        while i < len(self.pending):
            char = self.pending[i]
            if char == '\x1b':
                if i + 1 >= len(self.pending):
                    break
                if self.pending[i + 1] == '[':
                    match = re.match(r'\x1b\[([0-?]*)([ -/]*)([@-~])', self.pending[i:])
                    if not match:
                        break
                    self.csi(match[1], match[3])
                    i += len(match[0])
                    continue
                if self.pending[i + 1] == '7':
                    self.saved = self.x, self.y
                elif self.pending[i + 1] == '8':
                    self.x, self.y = self.saved
                i += 2
                continue
            if char == '\r':
                self.x = 0
            elif char == '\n':
                self.y += 1
            elif char == '\b':
                self.x = max(0, self.x - 1)
            elif char == '\t':
                self.x = min(self.width - 1, (self.x // 8 + 1) * 8)
            elif char >= ' ':
                if self.x >= self.width:
                    self.x = 0
                    self.y += 1
                if self.y >= self.height:
                    self.rows.pop(0)
                    self.rows.append([' '] * self.width)
                    self.y = self.height - 1
                self.rows[self.y][self.x] = char
                self.x += 1
            i += 1
        self.pending = self.pending[i:]

    def csi(self, parameters, final):
        if parameters.startswith('?'):
            if parameters == '?1049' and final in 'hl':
                self.clear()
            return
        values = [int(v) if v else 0 for v in parameters.split(';')]
        n = values[0] or 1
        if final in 'Hf':
            self.y = min(self.height - 1, n - 1)
            self.x = min(self.width - 1, (values[1] or 1) - 1 if len(values) > 1 else 0)
        elif final == 'A':
            self.y = max(0, self.y - n)
        elif final == 'B':
            self.y = min(self.height - 1, self.y + n)
        elif final == 'C':
            self.x = min(self.width - 1, self.x + n)
        elif final == 'D':
            self.x = max(0, self.x - n)
        elif final == 'G':
            self.x = min(self.width - 1, n - 1)
        elif final == 'd':
            self.y = min(self.height - 1, n - 1)
        elif final == 'J':
            mode = values[0]
            for y in range(self.height):
                for x in range(self.width):
                    if mode in (2, 3) or (mode == 0 and (y, x) >= (self.y, self.x)) or (mode == 1 and (y, x) <= (self.y, self.x)):
                        self.rows[y][x] = ' '
        elif final == 'K':
            for x in range(self.width):
                if values[0] == 2 or (values[0] == 0 and x >= self.x) or (values[0] == 1 and x <= self.x):
                    self.rows[self.y][x] = ' '
        elif final == 's':
            self.saved = self.x, self.y
        elif final == 'u':
            self.x, self.y = self.saved

    def text(self):
        return '\n'.join(''.join(row) for row in self.rows)
