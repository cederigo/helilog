-- RedefineTables
PRAGMA defer_foreign_keys=ON;
PRAGMA foreign_keys=OFF;
CREATE TABLE "new_Import" (
    "id" INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
    "format" TEXT NOT NULL,
    "description" TEXT,
    "rawDataPath" TEXT NOT NULL,
    "createdAt" DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
    "updatedAt" DATETIME NOT NULL,
    "status" TEXT NOT NULL DEFAULT 'running',
    "phase" TEXT,
    "message" TEXT,
    "processed" INTEGER,
    "total" INTEGER,
    "errorMessage" TEXT,
    "warnings" TEXT,
    "finishedAt" DATETIME
);
INSERT INTO "new_Import" ("createdAt", "description", "format", "id", "rawDataPath", "updatedAt") SELECT "createdAt", "description", "format", "id", "rawDataPath", "updatedAt" FROM "Import";
DROP TABLE "Import";
ALTER TABLE "new_Import" RENAME TO "Import";
PRAGMA foreign_keys=ON;
PRAGMA defer_foreign_keys=OFF;

-- Existing imports predate progress tracking; treat them all as finished.
UPDATE "Import" SET "status" = 'complete', "finishedAt" = "updatedAt";
