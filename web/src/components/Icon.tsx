import React from 'react';
import {
  File,
  FileArchive,
  FileCode,
  FileText,
  FileType,
  Film,
  Folder,
  FolderOpen,
  Image as ImageIcon,
  Music,
  Camera,
  Sparkles,
} from 'lucide-react';
import type { Entry } from '../types';

interface Props {
  entry: Pick<Entry, 'kind' | 'is_dir' | 'name'>;
  size?: number;
  className?: string;
  open?: boolean;
}

export const EntryIcon: React.FC<Props> = ({ entry, size = 18, className = '', open = false }) => {
  if (entry.is_dir) {
    return open ? (
      <FolderOpen size={size} className={`text-sky-400 ${className}`} />
    ) : (
      <Folder size={size} className={`text-sky-400 ${className}`} />
    );
  }
  switch (entry.kind) {
    case 'image':
      return <ImageIcon size={size} className={`text-emerald-400 ${className}`} />;
    case 'heic':
      return <Sparkles size={size} className={`text-emerald-400 ${className}`} />;
    case 'raw':
      return <Camera size={size} className={`text-amber-400 ${className}`} />;
    case 'video':
      return <Film size={size} className={`text-violet-400 ${className}`} />;
    case 'audio':
      return <Music size={size} className={`text-pink-400 ${className}`} />;
    case 'pdf':
      return <FileType size={size} className={`text-rose-400 ${className}`} />;
    case 'markdown':
      return <FileText size={size} className={`text-sky-300 ${className}`} />;
    case 'text':
      return <FileText size={size} className={`text-zinc-400 ${className}`} />;
    case 'code':
      return <FileCode size={size} className={`text-teal-400 ${className}`} />;
    case 'archive':
      return <FileArchive size={size} className={`text-orange-400 ${className}`} />;
    default:
      return <File size={size} className={`text-zinc-400 ${className}`} />;
  }
};
