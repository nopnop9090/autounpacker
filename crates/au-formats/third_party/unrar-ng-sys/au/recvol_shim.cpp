// autounpacker-Ergänzung: Wiederherstellung fehlender bzw. beschädigter
// RAR-Volumes aus Recovery-Volumes (`*.rev`) über den UnRAR-Code
// (`recvol.cpp`, `recvol3.cpp`, `recvol5.cpp`, `rs.cpp`, `rs16.cpp`).
// Die UnRAR-DLL-Schnittstelle bietet das nicht an; der Code ist aber Teil
// des freien UnRAR-Quellcodes (Wiederherstellen ist Entpacken, kein Packen).
//
// Lizenzhinweis (UnRAR-Lizenz, vendor/unrar/license.txt, Absatz 2):
//
//   UnRAR source code may be used in any software to handle
//   RAR archives without limitations free of charge, but cannot be
//   used to develop RAR (WinRAR) compatible archiver and to
//   re-create RAR compression algorithm, which is proprietary.
//   Distribution of modified UnRAR source code in separate form
//   or as a part of other software is permitted, provided that
//   full text of this paragraph, starting from "UnRAR source code"
//   words, is included in license, or in documentation if license
//   is not available, and in source code comments of resulting package.
#include "../vendor/unrar/rar.hpp"

// Rückgabe: 1 = wiederhergestellt, 0 = nicht möglich (zu wenige
// Recovery-Volumes, nichts zu tun, kein Set), < 0 = Fehler (-RAR_EXIT-Code,
// -1000 = Speicher, -1001 = unbekannt).
extern "C" int AuRecVolumesRestore(const wchar_t *Name, int Threads)
{
  try
  {
    CommandData Cmd;
    Cmd.Overwrite=OVERWRITE_ALL;
    Cmd.DisablePercentage=true;
    Cmd.DisableDone=true;
    Cmd.OpenShared=true;
    if (Threads>0 && Threads<=(int)MaxPoolThreads)
      Cmd.Threads=Threads;
    std::wstring ArcName(Name);
    Cmd.AddArcName(ArcName);
    ErrHandler.Clean();
    bool Ok=RecVolumesRestore(&Cmd,ArcName,true);
    return Ok ? 1 : 0;
  }
  catch (RAR_EXIT ErrCode)
  {
    return -(int)ErrCode;
  }
  catch (std::bad_alloc&)
  {
    return -1000;
  }
  catch (...)
  {
    return -1001;
  }
}
