package store

import (
	"context"
	"testing"

	"github.com/stretchr/testify/assert"
	"github.com/stretchr/testify/require"
)

func open(t *testing.T) *Store {
	t.Helper()
	store, err := Open(t.TempDir())
	if err != nil {
		panic(err)
	}
	t.Cleanup(func() { _ = store.Close() })
	return store
}

func TestPutThenGet(t *testing.T) {
	store := open(t)
	require.NoError(t, store.Put("a", []byte("1")))

	value, err := store.Get("a")
	require.NoError(t, err)
	assert.Equal(t, []byte("1"), value)
	assert.Equal(t, 1, store.Len())
}

func TestGetOfAMissingKey(t *testing.T) {
	_, err := open(t).Get("a")
	assert.ErrorIs(t, err, ErrNotFound)
}

func TestDelete(t *testing.T) {
	store := open(t)
	for _, key := range []string{"a", "b"} {
		t.Run(key, func(t *testing.T) {
			require.NoError(t, store.Put(key, nil))
			require.NoError(t, store.Delete(key))
			assert.Zero(t, store.Len(), "after %q", key)
		})
	}
}

func TestACanceledContextStopsTheScan(t *testing.T) {
	store := open(t)
	require.NoError(t, store.Put("a", nil))
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	err := store.Scan(ctx, func(key string) error {
		t.Errorf("%q was read", key)
		return nil
	})
	require.ErrorIs(t, err, context.Canceled)
}
