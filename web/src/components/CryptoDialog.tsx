import React, { useEffect, useState } from 'react';
import { Eye, EyeOff, FileText, Folder, Lock, Unlock } from 'lucide-react';
import { dirname } from '../lib/format';
import { useWorkspace } from '../store/workspace';

/**
 * Password prompt for the encryption / decryption of the selected entries.
 *
 * The password is sent with the request and never stored: neither the
 * browser nor the server keeps a copy of it.
 */
export const CryptoDialog: React.FC = () => {
  const target = useWorkspace((s) => s.cryptoTarget);
  const cancel = useWorkspace((s) => s.cancelCrypto);
  const commit = useWorkspace((s) => s.commitCrypto);
  const [password, setPassword] = useState('');
  const [confirm, setConfirm] = useState('');
  const [visible, setVisible] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    setPassword('');
    setConfirm('');
    setVisible(false);
    setBusy(false);
    setError(null);
  }, [target]);

  if (!target) return null;
  const encrypting = target.mode === 'encrypt';
  const count = target.entries.length;

  const submit = () => {
    if (busy) return;
    if (encrypting) {
      if (password.length < 8) {
        setError('The password needs at least 8 characters.');
        return;
      }
      if (password !== confirm) {
        setError('The two passwords are not the same.');
        return;
      }
    }
    setBusy(true);
    setError(null);
    void commit(password).finally(() => setBusy(false));
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 backdrop-blur-sm"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget && !busy) cancel();
      }}
    >
      <div className="w-[min(560px,92vw)] overflow-hidden rounded-xl border border-zinc-200 bg-white shadow-2xl dark:border-zinc-700 dark:bg-zinc-900">
        <div className="flex items-center gap-2 border-b border-zinc-200 px-4 py-3 text-sm font-medium dark:border-zinc-800">
          {encrypting ? (
            <Lock size={15} className="text-emerald-500" />
          ) : (
            <Unlock size={15} className="text-emerald-500" />
          )}
          {encrypting ? 'Encrypt' : 'Decrypt'} {count === 1 ? '1 entry' : `${count} entries`}
        </div>

        <div className="px-4 py-3">
          <div className="flex items-start gap-2 rounded-md border border-emerald-200 bg-emerald-50 px-3 py-2 text-xs text-emerald-800 dark:border-emerald-900 dark:bg-emerald-950/40 dark:text-emerald-300">
            {encrypting ? (
              <Lock size={14} className="mt-0.5 shrink-0" />
            ) : (
              <Unlock size={14} className="mt-0.5 shrink-0" />
            )}
            <span>
              {encrypting
                ? 'The encrypted copy is written next to the original and stays on this device. The original is left untouched — delete it yourself once the encrypted copy is there.'
                : 'The decrypted copy is written next to the encrypted file. An existing file is never overwritten.'}
            </span>
          </div>

          <ul className="mt-3 max-h-40 space-y-1 overflow-y-auto text-xs">
            {target.entries.map((e) => (
              <li key={e.path} className="flex items-center gap-2">
                {e.is_dir ? (
                  <Folder size={13} className="shrink-0 text-sky-500" />
                ) : (
                  <FileText size={13} className="shrink-0 text-zinc-400" />
                )}
                <span className="shrink-0 font-medium">{e.name}</span>
                <span className="min-w-0 flex-1 truncate text-zinc-500" title={e.path}>
                  {dirname(e.path) || '/'}
                </span>
              </li>
            ))}
          </ul>

          <form
            className="mt-3 space-y-2"
            onSubmit={(e) => {
              e.preventDefault();
              submit();
            }}
          >
            <label className="block">
              <span className="mb-1 block text-xs text-zinc-500">Password</span>
              <div className="relative">
                <input
                  type={visible ? 'text' : 'password'}
                  autoFocus
                  autoComplete="new-password"
                  value={password}
                  onChange={(e) => setPassword(e.target.value)}
                  disabled={busy}
                  className="w-full rounded-md border border-zinc-300 bg-white px-2.5 py-1.5 pr-8 text-sm outline-none focus:border-emerald-500 disabled:opacity-50 dark:border-zinc-700 dark:bg-zinc-950"
                />
                <button
                  type="button"
                  onClick={() => setVisible((v) => !v)}
                  title={visible ? 'Hide the password' : 'Show the password'}
                  className="absolute right-1 top-1/2 -translate-y-1/2 rounded p-1 text-zinc-400 hover:text-zinc-600 dark:hover:text-zinc-200"
                >
                  {visible ? <EyeOff size={13} /> : <Eye size={13} />}
                </button>
              </div>
            </label>

            {encrypting ? (
              <label className="block">
                <span className="mb-1 block text-xs text-zinc-500">Repeat the password</span>
                <input
                  type={visible ? 'text' : 'password'}
                  autoComplete="new-password"
                  value={confirm}
                  onChange={(e) => setConfirm(e.target.value)}
                  disabled={busy}
                  className="w-full rounded-md border border-zinc-300 bg-white px-2.5 py-1.5 text-sm outline-none focus:border-emerald-500 disabled:opacity-50 dark:border-zinc-700 dark:bg-zinc-950"
                />
              </label>
            ) : null}

            <p className="text-[11px] text-zinc-500">
              {encrypting
                ? 'There is no way to recover the password — keep it somewhere safe.'
                : 'A wrong password fails without writing anything.'}
            </p>

            {error ? <p className="text-xs text-rose-600 dark:text-rose-400">{error}</p> : null}
          </form>
        </div>

        <div className="flex items-center justify-end gap-2 border-t border-zinc-200 px-4 py-2.5 dark:border-zinc-800">
          <button
            type="button"
            onClick={cancel}
            disabled={busy}
            className="rounded-md px-3 py-1.5 text-xs text-zinc-600 hover:bg-zinc-100 disabled:opacity-40 dark:text-zinc-300 dark:hover:bg-zinc-800"
          >
            Cancel
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={submit}
            className="flex items-center gap-1.5 rounded-md bg-emerald-600 px-3 py-1.5 text-xs font-medium text-white hover:bg-emerald-700 disabled:opacity-40"
          >
            {encrypting ? <Lock size={13} /> : <Unlock size={13} />}
            {busy ? 'Working…' : encrypting ? 'Encrypt' : 'Decrypt'}
          </button>
        </div>
      </div>
    </div>
  );
};
