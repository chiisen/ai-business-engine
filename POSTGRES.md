# PostgreSQL 相容性驗證

在專用測試資料庫設定 libpq 連線環境，安裝 psycopg[binary] 3.3.11 並執行 `python3 tests/parity.py`。測試建立隨機名稱的資料表，結束時移除。請勿使用正式資料庫。

2026-12-26 在 macOS ARM64 以 PostgreSQL 18.7（僅 Unix socket）及 SQLite 3.53.1 實測。四個工作執行緒並行重送三筆事件。兩庫保留相同 UUID、UTC 秒與整數金額。台北時間 1 月 31 日實收 1,200 元、2 月 1 日退款 300 元。另核對 UTC 2 月 1 日零時的邊界事件。

SQLite STRICT 以 TEXT 保存 UUID 與 UTC，使用單一寫入者及有限鎖等待。台灣 1980 年後以 +08:00 分日。PostgreSQL 使用 UUID、TIMESTAMPTZ、BIGINT，透過 AT TIME ZONE 套用時區。SUM(BIGINT) 回傳 NUMERIC，轉回金額前須檢查範圍。兩者都用唯一鍵與 ON CONFLICT 去重。PostgreSQL 並行退款應鎖定訂單列再計算餘額，避免不同交易同時取得舊額度。

本實驗僅驗證事件語意。正式支援前須驗證版本化遷移、停止寫入與復原、最小權限、列級安全政策及連線重用時的租戶隔離。
