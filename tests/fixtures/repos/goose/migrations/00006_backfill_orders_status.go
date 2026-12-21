package migrations

import (
	"context"
	"database/sql"

	"github.com/pressly/goose/v3"
)

func init() {
	goose.AddMigrationContext(upBackfillOrdersStatus, downBackfillOrdersStatus)
}

func upBackfillOrdersStatus(ctx context.Context, tx *sql.Tx) error {
	_, err := tx.ExecContext(ctx, "UPDATE orders SET status = 'paid' WHERE status IS NULL")
	return err
}

func downBackfillOrdersStatus(ctx context.Context, tx *sql.Tx) error {
	return nil
}
